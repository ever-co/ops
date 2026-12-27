// SPDX-License-Identifier: Apache-2.0
//! The job queue (`ops_job`, data-model §3.1): claim, run, complete / retry with backoff / park.
//!
//! A claim stamps `claimed_at` and counts the attempt; a claim older than ten minutes is a worker
//! that died mid-job and is claimed again (every step that calls Ever One carries an idempotency key
//! derived from the job id, so a re-run never doubles a machine). Retryable failures come back after
//! `30 s · 2^(attempt-1)`, then hourly for as long as it takes (a command never expires: api-spec
//! §8A "commands stay as due jobs"; from [`ALERT_ATTEMPTS`] on every retry logs an error). A refusal
//! parks the job with its reason for staff (`/v1/staff/instances/{id}` shows it; `retry-step`
//! resumes it).

use std::sync::Arc;

pub use ever_ops_domain_instances::provision::ProvisionConfig;
use ever_ops_domain_instances::provision::{JobError, provision};
use ever_ops_platform_api::Provisioner;
use serde_json::Value;
use sqlx::{PgPool, Row};

/// Attempts after which every further retry logs at error level (about seven hours of backoff).
pub const ALERT_ATTEMPTS: i32 = 12;

/// Outbound webhook deliveries attempted together per run (each bounded by its own timeouts, so a run of the lane
/// lasts at most one attempt's time).
pub const DELIVERY_LANE: usize = 16;

/// Ever Now in the worker — "List on Ever Now" and purchases in: Ever Now's base URL, the instance's settings
/// (KEK, public URL) and what the activation e-mail of a sale needs.
#[derive(Clone)]
pub struct EverNowJobs {
    /// `EVER_OPS_EVER_NOW_URL` (`ever-now-fake` on a local stack).
    pub base_url: String,
    /// The connectors key and this instance's public URL.
    pub settings: ever_ops_domain_catalog::evernow::EverNowSettings,
    /// Where a sale's activation e-mail goes out (`EVER_OPS_MAIL_PROVIDER`; `none` delivers nothing and the
    /// link is issued by hand).
    pub mail: Arc<dyn ever_ops_notifier_api::MailSender>,
    /// "Ever Ops", or `EVER_OPS_BRAND_NAME` on a self-hosted instance.
    pub brand: String,
    /// How often each linked workspace's events are replayed (`EVER_OPS_EVER_NOW_CATCH_UP_SECS`, default 300 s):
    /// what a delivery missed arrives with the next replay.
    pub catch_up_every: std::time::Duration,
    /// How often every linked account's listing is read back into the price mirror
    /// (`EVER_OPS_EVER_NOW_READ_BACK_SECS`, default one hour; `listing.updated` events keep it fresh in between).
    pub read_back_every: std::time::Duration,
    /// Whether this worker **writes** to Ever Now — "List on Ever Now": creating accounts, pushing profiles,
    /// pausing (`EVER_OPS_EVER_NOW_PUSH`). Off, the worker only reads (events, sales, the buyer's contact) and
    /// the push jobs stay due: for a workspace whose accounts Ever Now manages itself.
    pub push: bool,
    /// How far the stored replay cursor trails the newest events (one minute): an event Ever Now commits late,
    /// behind one already read, is still picked up by the next replay.
    pub cursor_hold: std::time::Duration,
}

impl std::fmt::Debug for EverNowJobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EverNowJobs")
            .field("base_url", &self.base_url)
            .field("settings", &self.settings)
            .field("mail", &self.mail.provider())
            .field("brand", &self.brand)
            .field("catch_up_every", &self.catch_up_every)
            .field("read_back_every", &self.read_back_every)
            .field("push", &self.push)
            .field("cursor_hold", &self.cursor_hold)
            .finish()
    }
}

impl EverNowJobs {
    /// The jobs with the defaults: no mail leaves (`none`), the hosted brand, a replay every five minutes.
    #[must_use]
    pub fn new(
        base_url: String,
        settings: ever_ops_domain_catalog::evernow::EverNowSettings,
    ) -> Self {
        Self {
            base_url,
            settings,
            mail: Arc::new(ever_ops_plugin_notify::NoMail),
            brand: "Ever Ops".to_owned(),
            catch_up_every: std::time::Duration::from_secs(300),
            read_back_every: std::time::Duration::from_secs(3600),
            push: true,
            cursor_hold: std::time::Duration::from_mins(1),
        }
    }

    /// A seller-workspace client factory for this Ever Now.
    fn connect(
        &self,
    ) -> impl Fn(
        &str,
    ) -> Result<
        Box<dyn ever_ops_evernow_api::SellerWorkspaceApi>,
        ever_ops_evernow_api::EverNowError,
    > + Send
    + Sync
    + use<> {
        let base = self.base_url.clone();
        move |credential: &str| -> Result<
            Box<dyn ever_ops_evernow_api::SellerWorkspaceApi>,
            ever_ops_evernow_api::EverNowError,
        > {
            Ok(Box::new(ever_ops_plugin_evernow::EverNowHttp::new(
                &base, credential,
            )?))
        }
    }
}

/// Outbound webhooks in the worker: the connectors key, the allow-list and the network.
#[derive(Clone)]
pub struct WebhookJobs {
    /// The key the signing secrets are sealed under and `EVER_OPS_WEBHOOKS_ALLOW_HOSTS`.
    pub settings: ever_ops_plugin_webhooks::deliver::DeliverySettings,
    /// The network (`HttpNet`; tests pass their own).
    pub net: Arc<dyn ever_ops_plugin_webhooks::Net>,
}

impl std::fmt::Debug for WebhookJobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookJobs")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

/// What the worker can run.
#[derive(Clone)]
pub struct Jobs {
    /// Ever One's Provisioner (`platform-ever-one`, or `platform-fake` on a self-hosted test stack).
    pub provisioner: Option<Arc<dyn Provisioner>>,
    /// `instance.provision` settings.
    pub provision: ProvisionConfig,
    /// `catalog.sync_ever_now` + `ever_now.handle_event` + `ever_now.send_activation` (when Ever Now is
    /// configured).
    pub evernow: Option<EverNowJobs>,
    /// `webhook.fan_out` + `webhook.deliver` (when the connectors key is configured).
    pub webhooks: Option<WebhookJobs>,
    /// How often Ever One's event streams are pulled (`EVER_OPS_EVER_ONE_EVENTS_PULL_SECS`, default 30 s).
    pub events_pull_every: std::time::Duration,
    /// Where the worker's own mail goes out — the closing e-mail of an offboarded engagement
    /// (`EVER_OPS_MAIL_PROVIDER`; `none` delivers nothing).
    pub mail: Arc<dyn ever_ops_notifier_api::MailSender>,
    /// "Ever Ops", or `EVER_OPS_BRAND_NAME` on a self-hosted instance.
    pub brand: String,
}

impl Default for Jobs {
    fn default() -> Self {
        Self {
            provisioner: None,
            provision: ProvisionConfig::default(),
            evernow: None,
            webhooks: None,
            events_pull_every: std::time::Duration::from_secs(30),
            mail: Arc::new(ever_ops_plugin_notify::NoMail),
            brand: "Ever Ops".to_owned(),
        }
    }
}

impl std::fmt::Debug for Jobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Jobs")
            .field("provisioner", &self.provisioner.as_ref().map(|p| p.name()))
            .field("provision", &self.provision)
            .field("evernow", &self.evernow)
            .field("webhooks", &self.webhooks)
            .field("events_pull_every", &self.events_pull_every)
            .field("mail", &self.mail.provider())
            .field("brand", &self.brand)
            .finish()
    }
}

impl Jobs {
    /// The job kinds this worker claims.
    #[must_use]
    pub fn kinds(&self) -> Vec<&'static str> {
        // Ever One's events arrive by push (the api role) as well as by pull: they are applied with or without a
        // provisioner here (the provisioner only adds the machine views some events need)
        let mut k = vec![
            ever_ops_domain_instances::platform_events::JOB_HANDLE,
            // an ended engagement's offboarding record needs nothing but the database; its closing e-mails
            // are jobs of their own (a deployment that sends no mail completes them unsent)
            ever_ops_domain_engagements::offboarding::JOB_OFFBOARD,
            ever_ops_domain_engagements::offboarding::JOB_CLOSING_MAIL,
        ];
        if self.provisioner.is_some() {
            k.push("instance.provision");
        }
        if let Some(now) = &self.evernow {
            if now.push {
                k.push(ever_ops_domain_catalog::evernow::JOB_SYNC);
            }
            k.push(ever_ops_domain_catalog::evernow::JOB_EVENT);
            k.push(ever_ops_domain_engagements::purchases::JOB_ACTIVATION);
        }
        if self.webhooks.is_some() {
            k.push(ever_ops_db::events::JOB_WEBHOOK_FAN_OUT);
            k.push(ever_ops_plugin_webhooks::JOB_DELIVER);
        }
        k
    }
}

/// A claimed job.
#[derive(Debug, Clone)]
pub struct Claimed {
    /// `ops_job.id`.
    pub id: i64,
    /// Its kind.
    pub kind: String,
    /// Its payload.
    pub payload: Value,
    /// Attempts including this one.
    pub attempts: i32,
}

/// Claims the next due job of `kinds`.
///
/// # Errors
/// Database failures.
pub async fn claim(sys: &PgPool, kinds: &[&str]) -> Result<Option<Claimed>, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE ops_job SET claimed_at = now(), attempts = attempts + 1 \
         WHERE id = (SELECT id FROM ops_job WHERE kind = ANY ($1) AND completed_at IS NULL AND parked_at IS NULL \
                       AND (claimed_at IS NULL OR claimed_at < now() - interval '10 minutes') \
                       AND (run_at IS NULL OR run_at <= now()) \
                     ORDER BY run_at NULLS FIRST, id FOR UPDATE SKIP LOCKED LIMIT 1) \
         RETURNING id, kind, payload, attempts",
    )
    .bind(kinds)
    .fetch_optional(sys)
    .await?;
    row.map(|r| -> Result<Claimed, sqlx::Error> {
        Ok(Claimed {
            id: r.try_get("id")?,
            kind: r.try_get("kind")?,
            payload: r.try_get("payload")?,
            attempts: r.try_get("attempts")?,
        })
    })
    .transpose()
}

/// Backoff before attempt `attempts + 1`, in seconds.
#[must_use]
pub fn backoff_secs(attempts: i32) -> i64 {
    let exp = u32::try_from(attempts.saturating_sub(1).clamp(0, 7)).unwrap_or(7);
    (30_i64 << exp).min(3600)
}

async fn settle(
    sys: &PgPool,
    job: &Claimed,
    result: Result<(), JobError>,
) -> Result<(), sqlx::Error> {
    match result {
        Ok(()) => {
            sqlx::query("UPDATE ops_job SET completed_at = now(), last_error = NULL WHERE id = $1")
                .bind(job.id)
                .execute(sys)
                .await?;
        }
        Err(JobError::Retry(reason)) => {
            if job.attempts >= ALERT_ATTEMPTS {
                tracing::error!(job = job.id, kind = %job.kind, attempts = job.attempts, %reason, "job keeps failing; retrying hourly");
            } else {
                tracing::warn!(job = job.id, kind = %job.kind, attempts = job.attempts, %reason, "job will retry");
            }
            sqlx::query(
                "UPDATE ops_job SET claimed_at = NULL, run_at = now() + $2 * interval '1 second', last_error = $3 \
                 WHERE id = $1",
            )
            .bind(job.id)
            .bind(backoff_secs(job.attempts))
            .bind(&reason)
            .execute(sys)
            .await?;
        }
        Err(JobError::Park(reason)) => {
            tracing::warn!(job = job.id, kind = %job.kind, %reason, "job parked");
            sqlx::query("UPDATE ops_job SET parked_at = now(), claimed_at = NULL, last_error = $2 WHERE id = $1")
                .bind(job.id)
                .bind(&reason)
                .execute(sys)
                .await?;
        }
    }
    Ok(())
}

fn webhook_error(e: ever_ops_plugin_webhooks::deliver::JobFailure) -> JobError {
    match e {
        ever_ops_plugin_webhooks::deliver::JobFailure::Retry(m) => JobError::Retry(m),
        ever_ops_plugin_webhooks::deliver::JobFailure::Park(m) => JobError::Park(m),
    }
}

/// Runs an outbound-webhook job (`None` for any other kind).
async fn run_webhook(sys: &PgPool, jobs: &Jobs, job: &Claimed) -> Option<Result<(), JobError>> {
    let w = jobs.webhooks.as_ref()?;
    match job.kind.as_str() {
        ever_ops_db::events::JOB_WEBHOOK_FAN_OUT => Some(
            ever_ops_plugin_webhooks::deliver::fan_out(sys, &job.payload)
                .await
                .map(|n| tracing::debug!(job = job.id, queued = n, "webhook.fan_out done"))
                .map_err(webhook_error),
        ),
        ever_ops_plugin_webhooks::JOB_DELIVER => Some(
            ever_ops_plugin_webhooks::deliver::deliver(
                sys,
                &w.settings,
                w.net.as_ref(),
                &job.payload,
            )
            .await
            .map(|attempt| tracing::debug!(job = job.id, ?attempt, "webhook.deliver done"))
            .map_err(webhook_error),
        ),
        _ => None,
    }
}

/// How long the activation job (Ever Now's read-back of the buyer, then the mail) may take before it gives up
/// and retries; the sale's own attempt count parks it in the end.
const ACTIVATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);

/// How long one closing e-mail may take before the job gives up and retries (a mail server that never answers
/// must not hold the job loop).
const CLOSING_MAIL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// One owner's closing e-mail of an offboarding (`engagement.offboard_mail`). A failing send retries with the
/// queue's backoff and parks after [`ALERT_ATTEMPTS`] tries, so one bad address neither repeats another
/// owner's mail nor retries for ever.
async fn closing_mail(sys: &PgPool, jobs: &Jobs, job: &Claimed) -> Result<(), JobError> {
    use ever_ops_domain_engagements::offboarding::{ClosingMail, send_closing_mail};
    let id = |key: &str| {
        job.payload[key]
            .as_str()
            .and_then(|s| uuid::Uuid::parse_str(s).ok())
            .ok_or_else(|| JobError::Park(format!("payload has no {key}")))
    };
    let (engagement, user) = (id("engagement_id")?, id("user_id")?);
    let sent = tokio::time::timeout(
        CLOSING_MAIL_TIMEOUT,
        send_closing_mail(sys, jobs.mail.as_ref(), &jobs.brand, engagement, user),
    )
    .await
    .map_err(|_| "the mail server did not answer in time".to_owned())
    .and_then(|r| r.map_err(|e| format!("database: {e}")));
    let failure = match sent {
        Ok(ClosingMail::Failed(reason)) | Err(reason) => reason,
        Ok(outcome) => {
            tracing::debug!(job = job.id, %engagement, ?outcome, "engagement.offboard_mail done");
            return Ok(());
        }
    };
    if job.attempts >= ALERT_ATTEMPTS {
        return Err(JobError::Park(format!(
            "the closing e-mail of the offboarding was not sent after {} tries: {failure}",
            job.attempts
        )));
    }
    Err(JobError::Retry(failure))
}

/// A sale's activation e-mail (`ever_now.send_activation`): Ever Now is asked for the buyer and a mail is sent,
/// so the job has a time limit — neither can hold the loop. The sale's own attempt count parks it in the end.
async fn activation(sys: &PgPool, c: &EverNowJobs, job: &Claimed) -> Result<(), JobError> {
    let slot = job.payload["slot"]
        .as_str()
        .ok_or_else(|| JobError::Park("payload has no slot id".to_owned()))?;
    let settings = ever_ops_domain_engagements::purchases::ActivationSettings {
        ever_now: c.settings.clone(),
        brand: c.brand.clone(),
    };
    let connect = c.connect();
    let sent = tokio::time::timeout(
        ACTIVATION_TIMEOUT,
        ever_ops_domain_engagements::purchases::send_activation(
            sys,
            &settings,
            &connect,
            c.mail.as_ref(),
            slot,
        ),
    )
    .await;
    match sent {
        Ok(done) => done
            .map(|outcome| {
                tracing::debug!(job = job.id, slot, outcome, "ever_now.send_activation done");
            })
            .map_err(sync_error),
        Err(_) => Err(JobError::Retry(
            "Ever Now or the mail server did not answer in time".to_owned(),
        )),
    }
}

/// Runs one claimed job.
pub async fn run_one(sys: &PgPool, jobs: &Jobs, job: &Claimed) -> Result<(), JobError> {
    if let Some(result) = run_webhook(sys, jobs, job).await {
        return result;
    }
    match (job.kind.as_str(), &jobs.provisioner) {
        (ever_ops_domain_instances::platform_events::JOB_HANDLE, p) => {
            let inbox = job.payload["inbox"]
                .as_i64()
                .ok_or_else(|| JobError::Park("payload has no inbox id".to_owned()))?;
            ever_ops_domain_instances::platform_events::handle(
                sys,
                p.as_deref(),
                inbox,
                job.attempts,
            )
            .await
            .map(|outcome| {
                tracing::debug!(job = job.id, inbox, outcome, "platform.handle_event done");
            })
        }
        (ever_ops_domain_engagements::offboarding::JOB_OFFBOARD, _) => {
            let engagement = job.payload["engagement_id"]
                .as_str()
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
                .ok_or_else(|| JobError::Park("payload has no engagement id".to_owned()))?;
            ever_ops_domain_engagements::offboarding::advance(sys, &jobs.brand, engagement)
                .await
                .map(|outcome| {
                    tracing::debug!(job = job.id, %engagement, outcome, "engagement.offboard done");
                })
                .map_err(|e| JobError::Retry(format!("database: {e}")))
        }
        (ever_ops_domain_engagements::offboarding::JOB_CLOSING_MAIL, _) => {
            closing_mail(sys, jobs, job).await
        }
        ("instance.provision", Some(p)) => {
            provision(sys, p.as_ref(), &jobs.provision, job.id, &job.payload)
                .await
                .map(|outcome| tracing::debug!(job = job.id, ?outcome, "instance.provision done"))
        }
        (kind, _) => match (kind, &jobs.evernow) {
            (ever_ops_domain_catalog::evernow::JOB_SYNC, Some(c)) => {
                let link = job.payload["link"]
                    .as_str()
                    .and_then(|l| uuid::Uuid::parse_str(l).ok())
                    .ok_or_else(|| JobError::Park("payload has no link id".to_owned()))?;
                let connect = c.connect();
                // the sweep's jobs push even an unchanged profile (drift repair)
                let force = job.payload["sweep"].as_bool().unwrap_or(false);
                ever_ops_domain_catalog::evernow::sync_link(sys, &c.settings, &connect, link, force)
                    .await
                    .map(|outcome| tracing::debug!(job = job.id, %link, outcome, "catalog.sync_ever_now done"))
                    .map_err(sync_error)
            }
            (ever_ops_domain_catalog::evernow::JOB_EVENT, Some(_)) => {
                let inbox = job.payload["inbox"]
                    .as_i64()
                    .ok_or_else(|| JobError::Park("payload has no inbox id".to_owned()))?;
                // the five sale events become engagements and hours; everything else is the catalogue's
                ever_ops_domain_engagements::purchases::handle_event(sys, inbox)
                    .await
                    .map(|outcome| {
                        tracing::debug!(job = job.id, inbox, outcome, "ever_now.handle_event done");
                    })
                    .map_err(sync_error)
            }
            (ever_ops_domain_engagements::purchases::JOB_ACTIVATION, Some(c)) => {
                activation(sys, c, job).await
            }
            _ => Err(JobError::Park(format!("no handler for job kind `{kind}`"))),
        },
    }
}

fn sync_error(e: ever_ops_domain_catalog::evernow::SyncError) -> JobError {
    match e {
        ever_ops_domain_catalog::evernow::SyncError::Retry(m) => JobError::Retry(m),
        ever_ops_domain_catalog::evernow::SyncError::Park(m) => JobError::Park(m),
    }
}

/// Replays the events of every linked seller workspace from where its last replay stopped (the catch-up of
/// purchases in): returns `(events read, events that were new)`. One provider's failure never stops the others.
pub async fn catch_up_ever_now(sys: &PgPool, jobs: &Jobs) -> (usize, usize) {
    let Some(c) = &jobs.evernow else {
        return (0, 0);
    };
    let providers = match ever_ops_domain_engagements::purchases::linked_providers(sys).await {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(error = %err, "Ever Now catch-up: reading the linked providers failed");
            return (0, 0);
        }
    };
    let connect = c.connect();
    let (mut read, mut stored) = (0, 0);
    for provider in providers {
        match ever_ops_domain_engagements::purchases::catch_up(
            sys,
            &c.settings,
            &connect,
            provider,
            5,
            c.cursor_hold,
        )
        .await
        {
            Ok(done) => {
                read += done.read;
                stored += done.stored;
                if done.stored > 0 {
                    tracing::info!(%provider, read = done.read, new = done.stored, "Ever Now events caught up");
                }
            }
            Err(err) => tracing::warn!(%provider, error = ?err, "Ever Now catch-up failed"),
        }
    }
    (read, stored)
}

/// Reads every linked provider's listings back from Ever Now into the price mirror (read only): returns
/// `(listings read, mirrors changed)`. One provider's failure never stops the others.
pub async fn read_back_ever_now(sys: &PgPool, jobs: &Jobs) -> (usize, usize) {
    let Some(c) = &jobs.evernow else {
        return (0, 0);
    };
    let providers = match ever_ops_domain_engagements::purchases::linked_providers(sys).await {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(error = %err, "Ever Now read-back: reading the linked providers failed");
            return (0, 0);
        }
    };
    let connect = c.connect();
    let (mut read, mut changed) = (0, 0);
    for provider in providers {
        match ever_ops_domain_catalog::evernow::read_back(sys, &c.settings, &connect, provider)
            .await
        {
            Ok(done) => {
                read += done.read;
                changed += done.changed;
                if done.changed > 0 || !done.failed.is_empty() {
                    tracing::info!(%provider, read = done.read, changed = done.changed, failed = done.failed.len(),
                        "Ever Now listings read back");
                }
            }
            Err(err) => tracing::warn!(%provider, error = ?err, "Ever Now read-back failed"),
        }
    }
    (read, changed)
}

/// Claims and runs up to `max` due jobs; returns how many ran.
///
/// # Errors
/// Database failures of the queue itself (a job's own failure is recorded on the job).
pub async fn run_due(sys: &PgPool, jobs: &Jobs, max: usize) -> Result<usize, sqlx::Error> {
    run_due_measured(sys, jobs, max, &crate::WorkerMetrics::default()).await
}

/// [`run_due`], recording each job's outcome and duration in `metrics` (`ever_ops_jobs_total`,
/// `ever_ops_job_duration_seconds`).
///
/// # Errors
/// Database failures of the queue itself.
pub async fn run_due_measured(
    sys: &PgPool,
    jobs: &Jobs,
    max: usize,
    metrics: &crate::WorkerMetrics,
) -> Result<usize, sqlx::Error> {
    let kinds = jobs.kinds();
    if kinds.is_empty() {
        return Ok(0);
    }
    // outbound webhook deliveries run in their own lane (below): a slow endpoint never holds the queue
    let serial: Vec<&str> = kinds
        .iter()
        .copied()
        .filter(|k| *k != ever_ops_plugin_webhooks::JOB_DELIVER)
        .collect();
    let mut n = 0;
    while n < max && !serial.is_empty() {
        let Some(job) = claim(sys, &serial).await? else {
            break;
        };
        n += 1;
        let started = std::time::Instant::now();
        let result = run_one(sys, jobs, &job).await;
        let outcome = if result.is_ok() { "ok" } else { "failed" };
        metrics.job(&job.kind, outcome, started.elapsed().as_secs_f64());
        settle(sys, &job, result).await?;
    }
    if kinds.contains(&ever_ops_plugin_webhooks::JOB_DELIVER) {
        let mut batch = Vec::new();
        while batch.len() < DELIVERY_LANE {
            match claim(sys, &[ever_ops_plugin_webhooks::JOB_DELIVER]).await? {
                Some(job) => batch.push(job),
                None => break,
            }
        }
        let runs = futures_util::future::join_all(batch.iter().map(|job| async move {
            let started = std::time::Instant::now();
            let result = run_one(sys, jobs, job).await;
            (job, result, started.elapsed())
        }))
        .await;
        for (job, result, took) in runs {
            n += 1;
            let outcome = if result.is_ok() { "ok" } else { "failed" };
            metrics.job(&job.kind, outcome, took.as_secs_f64());
            settle(sys, job, result).await?;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps() {
        assert_eq!(backoff_secs(1), 30);
        assert_eq!(backoff_secs(2), 60);
        assert_eq!(backoff_secs(4), 240);
        assert_eq!(backoff_secs(11), 3600);
        assert_eq!(
            Jobs::default().kinds(),
            [
                ever_ops_domain_instances::platform_events::JOB_HANDLE,
                ever_ops_domain_engagements::offboarding::JOB_OFFBOARD,
                ever_ops_domain_engagements::offboarding::JOB_CLOSING_MAIL
            ]
        );
    }
}
