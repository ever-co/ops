// SPDX-License-Identifier: Apache-2.0
//! The worker job `instance.provision` (api-spec §8A): asks Ever One for the instance's machine.
//!
//! 1. registers the provider as an Ever One tenant if Ever One does not know it yet (platform-default
//!    quota; the onboarding call proper arrives with provider onboarding to Ever One);
//! 2. mints the enrollment token the machine will present at `/v1/instance/enroll` — **once per
//!    job**: its SHA-256 goes to `enrollment_tokens` and the token itself to the job's payload in
//!    the same transaction, so every retry sends Ever One the byte-identical request under the same
//!    idempotency key (Ever One answers a key replayed with another body `409 idempotency_mismatch`).
//!    The token leaves the payload as soon as the machine is mirrored (or the job fails);
//!    `ops_job` is readable by the worker role only;
//! 3. `POST /v1/machines` with tenant = provider, client = customer org, labels `engagement`
//!    (required for caller `ever-ops`), `agent`, `tier`, `release` and `team_engagement` for team
//!    engagements, idempotency key `<job>.create`;
//! 4. mirrors the machine (`machines`) and moves the instance `requested → provisioning`, with its
//!    state transition and the outbox events, in one transaction.
//!
//! Ever One unavailable → the job retries with backoff, forever at the cap (no Ever Ops state is
//! lost, §8A failure policy). Ever One refuses the **request** (policy, quota, invalid) → the
//! instance is `failed` and the job parked with the reason. Ever One refuses the **caller**
//! (certificate, registration, a key mismatch) → the job is parked, the instance stays `requested`,
//! and staff resume it with `POST /v1/staff/instances/{id}/retry-step` once fixed.

use std::collections::BTreeMap;

use base64::Engine as _;
use ever_ops_platform_api::{
    EnrollmentToken, ImageChoice, Isolation, MachineRequest, MachineSpec, MachineView, Mode,
    PlatformError, Provisioner, SizeClass,
};
use rand::RngCore as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use sqlx::{PgPool, Row};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

/// What the job needs besides the provisioner.
#[derive(Debug, Clone)]
pub struct ProvisionConfig {
    /// The residency code sent with every machine (PS §8.6; `EVER_OPS_PLATFORM_RESIDENCY`, default `eu`).
    pub residency: String,
    /// How long an enrollment token stays valid.
    pub enrollment_ttl: Duration,
}

impl Default for ProvisionConfig {
    fn default() -> Self {
        Self {
            residency: "eu".to_owned(),
            enrollment_ttl: Duration::hours(24),
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The machine was requested and mirrored.
    Provisioned {
        /// Ever One's machine id.
        machine_id: String,
    },
    /// Nothing to do (the instance already left `requested`).
    Skipped(String),
}

/// Why a run did not finish.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    /// Try again later.
    #[error("retry: {0}")]
    Retry(String),
    /// Do not retry: staff must look (the reason is stored on the job).
    #[error("parked: {0}")]
    Park(String),
}

impl From<sqlx::Error> for JobError {
    fn from(e: sqlx::Error) -> Self {
        Self::Retry(format!("database: {e}"))
    }
}

/// A new enrollment token: `etie_` + 32 random bytes (base64url).
fn new_token() -> String {
    let mut bytes = [0_u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!(
        "etie_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

/// The `release` label: `<agent slug>_<version>`. Contract label values are `[A-Za-z0-9._-]{0,63}`,
/// so the `<slug>@<version>` of api-spec §8A is written with `_` (never part of a slug); any other
/// character becomes `-`.
fn release_label(agent: &str, version: &str) -> String {
    format!("{agent}_{version}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .take(63)
        .collect()
}

/// Ever Ops's backend enum for Ever One's backend name.
pub(crate) fn backend_of(name: &str) -> &'static str {
    match name {
        "hetzner" => "hetzner",
        "proxmox" => "proxmox",
        "kubernetes" | "k8s" | "kubevirt" => "kubernetes",
        "ever_node" | "ever-node" => "ever_node",
        _ => "other_cloud",
    }
}

fn state_of(m: &MachineView) -> String {
    serde_json::to_value(m.state)
        .ok()
        .and_then(|v| v.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "creating".to_owned())
}

/// The job's enrollment token: the one an earlier attempt minted (from the payload), or a new one
/// stored — hash in `enrollment_tokens`, token in the job — in one transaction.
async fn token_of(
    sys: &PgPool,
    job_id: i64,
    instance: Uuid,
    payload: &Value,
    ttl: Duration,
) -> Result<EnrollmentToken, JobError> {
    if let (Some(token), Some(at)) = (
        payload["enroll"]["token"].as_str(),
        payload["enroll"]["expires_at"].as_str(),
    ) && let Ok(expires_at) = OffsetDateTime::parse(at, &Rfc3339)
    {
        return Ok(EnrollmentToken {
            token: token.to_owned(),
            expires_at,
        });
    }
    let token = new_token();
    // Whole seconds: the stored RFC 3339 text must parse back to the identical value.
    let expires_at = (OffsetDateTime::now_utc() + ttl)
        .replace_nanosecond(0)
        .unwrap_or_else(|_| OffsetDateTime::now_utc() + ttl);
    let at = expires_at
        .format(&Rfc3339)
        .map_err(|e| JobError::Park(e.to_string()))?;
    let mut tx = sys.begin().await?;
    sqlx::query(
        "/* tenancy: worker job — the token belongs to the job's instance */ \
         INSERT INTO enrollment_tokens (token_sha256, instance_id, expires_at) VALUES ($1, $2, $3)",
    )
    .bind(Sha256::digest(token.as_bytes()).to_vec())
    .bind(instance)
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE ops_job SET payload = payload || jsonb_build_object('enroll', $2::jsonb) WHERE id = $1",
    )
    .bind(job_id)
    .bind(json!({ "token": token, "expires_at": at }))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(EnrollmentToken { token, expires_at })
}

/// Runs one `instance.provision` job.
///
/// # Errors
/// [`JobError::Retry`] when Ever One or the database is unavailable, [`JobError::Park`] when Ever
/// One refuses (the request: the instance is then `failed`; the caller: it stays `requested`).
#[allow(
    clippy::too_many_lines,
    reason = "the job's steps in order, each with its failure rule"
)]
pub async fn provision(
    sys: &PgPool,
    p: &dyn Provisioner,
    cfg: &ProvisionConfig,
    job_id: i64,
    payload: &Value,
) -> Result<Outcome, JobError> {
    let instance: Uuid = payload["instance_id"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| JobError::Park("payload without instance_id".to_owned()))?;
    let row = sqlx::query(
        "/* tenancy: worker job on the system pool — the instance its job names */ \
         SELECT i.org_id, i.provider_id, i.engagement_id, i.state::text AS state, i.managed, i.is_trial, \
                a.slug::text AS agent, a.tier::text AS tier, r.version::text AS release, e.kind::text AS kind, \
                e.state::text AS e_state \
         FROM agent_instances i JOIN agent_profiles a ON a.id = i.agent_profile_id \
         JOIN agent_releases r ON r.id = i.release_id JOIN engagements e ON e.id = i.engagement_id WHERE i.id = $1",
    )
    .bind(instance)
    .fetch_optional(sys)
    .await?
    .ok_or_else(|| JobError::Park(format!("instance {instance} does not exist")))?;
    let state: String = row.try_get("state")?;
    if state != "requested" {
        return Ok(Outcome::Skipped(format!("instance is {state}")));
    }
    // A suspended engagement holds its instances: no machine until staff resume it (the job retries).
    if row.try_get::<String, _>("e_state")? == "paused" {
        return Err(JobError::Retry(
            "the engagement is suspended: provisioning waits".to_owned(),
        ));
    }
    let org: Uuid = row.try_get("org_id")?;
    let provider: Uuid = row.try_get("provider_id")?;
    let engagement: Uuid = row.try_get("engagement_id")?;
    let agent: String = row.try_get("agent")?;
    let tenant = provider.to_string();

    if let Err(e) = p.ensure_tenant(&tenant, &format!("{job_id}.tenant")).await {
        return refusal(sys, instance, org, provider, job_id, e).await;
    }

    let enrollment = token_of(sys, job_id, instance, payload, cfg.enrollment_ttl).await?;
    let mut labels = BTreeMap::from([
        ("engagement".to_owned(), Some(engagement.to_string())),
        ("agent".to_owned(), Some(agent.clone())),
        ("tier".to_owned(), Some(row.try_get::<String, _>("tier")?)),
        (
            "release".to_owned(),
            Some(release_label(&agent, &row.try_get::<String, _>("release")?)),
        ),
    ]);
    if row.try_get::<String, _>("kind")? == "team" {
        labels.insert("team_engagement".to_owned(), Some(engagement.to_string()));
    }
    let size_class = match payload["size"].as_str() {
        Some("small") => Some(SizeClass::Small),
        Some("standard") => Some(SizeClass::Standard),
        Some("heavy") => Some(SizeClass::Heavy),
        _ => None,
    };
    let spec = MachineSpec {
        instance_id: instance.to_string(),
        tenant_id: tenant,
        client_id: Some(org.to_string()),
        labels,
        managed: row.try_get("managed")?,
        mode: if row.try_get::<bool, _>("is_trial")? {
            Mode::Trial
        } else {
            Mode::Production
        },
        residency: cfg.residency.clone(),
        backend: "auto".to_owned(),
        target_id: None,
        machine: MachineRequest {
            size_class,
            disk_gb: None,
            egress_profile: Vec::new(),
            isolation: if payload["isolation"].as_str() == Some("vm") {
                Isolation::Vm
            } else {
                Isolation::Sandbox
            },
        },
        egress_allow: None,
        image: ImageChoice::default(),
        enrollment,
    };
    let accepted = match p.create_machine(&spec, &format!("{job_id}.create")).await {
        Ok(a) => a,
        Err(e) => return refusal(sys, instance, org, provider, job_id, e).await,
    };
    let view = match p.machine(&accepted.machine_id).await {
        Ok(v) => v,
        Err(e) => return Err(JobError::Retry(format!("machine read: {e}"))),
    };

    let mut tx = sys.begin().await?;
    let machine_row: Uuid = sqlx::query_scalar(
        "INSERT INTO machines (platform_machine_id, backend, backend_ref, region, server_type, image, isolation, state, \
           last_event_at) VALUES ($1, $2::machine_backend, $3, $4, $5, $6, $7, $8, now()) \
         ON CONFLICT (platform_machine_id) DO UPDATE SET state = EXCLUDED.state, last_event_at = now() RETURNING id",
    )
    .bind(&view.machine_id)
    .bind(backend_of(&view.backend))
    .bind(
        view.provider_server_id
            .clone()
            .unwrap_or_else(|| view.machine_id.clone()),
    )
    .bind(view.location.clone().unwrap_or_else(|| view.target_id.clone()))
    .bind(
        view.size_name
            .clone()
            .unwrap_or_else(|| format!("{:?}", spec.size_class()).to_lowercase()),
    )
    .bind(
        view.image_version
            .clone()
            .unwrap_or_else(|| "pending".to_owned()),
    )
    .bind(view.isolation.as_str())
    .bind(state_of(&view))
    .fetch_one(&mut *tx)
    .await?;
    let moved = sqlx::query(
        "UPDATE agent_instances SET machine_id = $3, state = 'provisioning', updated_at = now() \
         WHERE id = $1 AND provider_id = $2 AND state = 'requested'",
    )
    .bind(instance)
    .bind(provider)
    .bind(machine_row)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if moved == 0 {
        // The instance moved on meanwhile (the engagement ended): keep the machine linked, so the
        // offboarding job finds it and destroys it — never an orphan machine.
        sqlx::query(
            "UPDATE agent_instances SET machine_id = $3, updated_at = now() \
             WHERE id = $1 AND provider_id = $2 AND machine_id IS NULL",
        )
        .bind(instance)
        .bind(provider)
        .bind(machine_row)
        .execute(&mut *tx)
        .await?;
    }
    if moved == 1 {
        sqlx::query(
            "INSERT INTO instance_state_transitions (instance_id, org_id, provider_id, from_state, to_state, actor) \
             VALUES ($1, $2, $3, 'requested', 'provisioning', 'worker')",
        )
        .bind(instance)
        .bind(org)
        .bind(provider)
        .execute(&mut *tx)
        .await?;
        let data = json!({ "instance_id": instance, "engagement_id": engagement, "state": "provisioning",
                           "platform_machine_id": view.machine_id });
        for topic in [format!("org:{org}"), format!("provider:{provider}")] {
            ever_ops_db::events::emit(&mut tx, &topic, "instance.provisioning", &data)
                .await
                .map_err(|e| JobError::Retry(e.to_string()))?;
        }
    }
    forget_token(&mut tx, job_id).await?;
    tx.commit().await?;
    tracing::info!(%instance, machine = %view.machine_id, pjob = %accepted.pjob_id, "instance.provision: machine requested");
    Ok(Outcome::Provisioned {
        machine_id: view.machine_id,
    })
}

/// The token has done its job (or never will): it leaves the job's payload.
async fn forget_token(conn: &mut sqlx::PgConnection, job_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE ops_job SET payload = payload - 'enroll' WHERE id = $1")
        .bind(job_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Sorts an Ever One failure: later (retry), the caller's fault (park, instance untouched), or the
/// request's (instance `failed`, park).
async fn refusal(
    sys: &PgPool,
    instance: Uuid,
    org: Uuid,
    provider: Uuid,
    job_id: i64,
    e: PlatformError,
) -> Result<Outcome, JobError> {
    match e {
        e if e.retryable() => Err(JobError::Retry(e.to_string())),
        e @ (PlatformError::Misconfigured { .. } | PlatformError::UnknownTenant(_)) => {
            Err(JobError::Park(e.to_string()))
        }
        e => fail(sys, instance, org, provider, job_id, &e.to_string()).await,
    }
}

/// Ever One refused the request: the instance is `failed` (with its transition and event) and the
/// job parked.
async fn fail(
    sys: &PgPool,
    instance: Uuid,
    org: Uuid,
    provider: Uuid,
    job_id: i64,
    reason: &str,
) -> Result<Outcome, JobError> {
    let mut tx = sys.begin().await?;
    let moved = sqlx::query(
        "UPDATE agent_instances SET state = 'failed', updated_at = now() \
         WHERE id = $1 AND provider_id = $2 AND state = 'requested'",
    )
    .bind(instance)
    .bind(provider)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if moved == 1 {
        sqlx::query(
            "INSERT INTO instance_state_transitions (instance_id, org_id, provider_id, from_state, to_state, actor) \
             VALUES ($1, $2, $3, 'requested', 'failed', 'platform')",
        )
        .bind(instance)
        .bind(org)
        .bind(provider)
        .execute(&mut *tx)
        .await?;
        let data = json!({ "instance_id": instance, "state": "failed", "reason": reason });
        ever_ops_db::events::emit(
            &mut tx,
            &format!("provider:{provider}"),
            "instance.failed",
            &data,
        )
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    }
    forget_token(&mut tx, job_id).await?;
    tx.commit().await?;
    Err(JobError::Park(reason.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_backends() {
        let a = new_token();
        assert!(a.starts_with("etie_") && a.len() > 40);
        assert_ne!(a, new_token());
        assert_eq!(backend_of("kubernetes"), "kubernetes");
        assert_eq!(backend_of("aws"), "other_cloud");
        assert_eq!(release_label("jolt", "1.4.0+b7"), "jolt_1.4.0-b7");
    }
}
