// SPDX-License-Identifier: Apache-2.0
//! The `worker` role (tier T6 role lib).
//!
//! The loop probes the system pool and runs due jobs from `ops_job`, claimed with
//! `FOR UPDATE SKIP LOCKED` on the system pool (`ever_ops_worker`), so any number of workers share
//! the queue. Job kinds: it runs `instance.provision` (Ever One machines,
//! api-spec §8A) when a provisioner is configured — without one those jobs stay due, which is the
//! §8A failure policy ("commands stay as due jobs"). Between jobs it runs the retention sweeps
//! (unconfirmed provider applications, the gateway's raw deliveries and connect states).

pub mod jobs;
pub mod metrics;

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sqlx::PgPool;

pub use jobs::Jobs;
pub use metrics::WorkerMetrics;

/// Liveness of the worker loop.
#[derive(Debug, Default)]
pub struct WorkerHealth {
    ticks: AtomicU64,
    db_failures: AtomicU64,
    jobs_run: AtomicU64,
    /// The registry metrics (`ever_ops_jobs_*`), rendered on the metrics port.
    pub metrics: WorkerMetrics,
}

impl WorkerHealth {
    /// Loop iterations so far.
    pub fn ticks(&self) -> u64 {
        self.ticks.load(Ordering::Relaxed)
    }

    /// Database probes that failed.
    pub fn db_failures(&self) -> u64 {
        self.db_failures.load(Ordering::Relaxed)
    }

    /// Jobs run (any outcome).
    pub fn jobs_run(&self) -> u64 {
        self.jobs_run.load(Ordering::Relaxed)
    }
}

/// Purges unconfirmed provider applications whose confirmation link expired (logged, never fatal).
async fn purge_unconfirmed_applications(sys: &PgPool) {
    let purged = match sys.acquire().await {
        Ok(mut conn) => ever_ops_domain_providers::onboarding::purge_unconfirmed(&mut conn).await,
        Err(err) => Err(err),
    };
    match purged {
        Ok(0) => {}
        Ok(n) => tracing::info!(purged = n, "unconfirmed provider applications purged"),
        Err(err) => {
            tracing::warn!(error = %err, "purging unconfirmed provider applications failed");
        }
    }
}

/// Sweeps the gateway's transients — raw deliveries past their 72 h, lapsed connect states (connector-gateway-spec
/// §11.5; logged, never fatal).
async fn sweep_gateway(sys: &PgPool) {
    let swept = match sys.acquire().await {
        Ok(mut conn) => ever_ops_domain_gateway::ingress::sweep(&mut conn).await,
        Err(err) => Err(err),
    };
    match swept {
        Ok(s) if s == ever_ops_domain_gateway::ingress::Swept::default() => {}
        Ok(s) => tracing::info!(
            raw_payloads = s.raw_payloads,
            connection_states = s.connection_states,
            "gateway transients swept"
        ),
        Err(err) => tracing::warn!(error = %err, "sweeping the gateway's transients failed"),
    }
}

/// The longest one pass over Ever Now (the events replay, the listings read-back) may take before it is
/// dropped; whatever it stored stays, and the next pass goes on from there.
const EVER_NOW_PASS_LIMIT: Duration = Duration::from_mins(5);

/// Pulls Ever One's events by cursor (the pull half of their delivery, api-spec §8A).
async fn pull_ever_one(
    sys: &PgPool,
    health: &WorkerHealth,
    provisioner: &dyn ever_ops_platform_api::Provisioner,
) {
    use ever_ops_domain_instances::platform_events::PullOutcome;
    for (stream, outcome) in
        ever_ops_domain_instances::platform_events::pull(sys, provisioner).await
    {
        health.metrics.pull(stream.as_str(), outcome.as_str());
        match outcome {
            PullOutcome::Ok(0) | PullOutcome::Busy => {}
            PullOutcome::Ok(n) => {
                tracing::debug!(stream = stream.as_str(), new = n, "Ever One events pulled");
            }
            PullOutcome::Reset(n) => {
                tracing::warn!(
                    stream = stream.as_str(),
                    new = n,
                    "Ever One event cursor reset"
                );
            }
            PullOutcome::Failed(why) => {
                tracing::warn!(stream = stream.as_str(), %why, "pulling Ever One's events failed");
            }
        }
    }
}

/// Starts one of Ever Now's passes as its own task, with a time limit — unless the earlier one of its kind
/// still runs. `true` when it started. The pass answers `(read, new or changed)`.
fn spawn_ever_now_pass(
    busy: &Arc<std::sync::atomic::AtomicBool>,
    what: &'static str,
    pass: impl Future<Output = (usize, usize)> + Send + 'static,
) -> bool {
    if busy.swap(true, Ordering::AcqRel) {
        return false;
    }
    let busy = busy.clone();
    tokio::spawn(async move {
        if let Ok((read, new)) = tokio::time::timeout(EVER_NOW_PASS_LIMIT, pass).await {
            tracing::debug!(pass = what, read, new, "Ever Now pass done");
        } else {
            tracing::warn!(
                pass = what,
                "an Ever Now pass ran out of time; the next one goes on"
            );
        }
        busy.store(false, Ordering::Release);
    });
    true
}

/// Runs the worker loop until `shutdown` resolves.
pub async fn run(
    sys: PgPool,
    health: Arc<WorkerHealth>,
    tick: Duration,
    jobs: Arc<Jobs>,
    shutdown: impl Future<Output = ()>,
) {
    tracing::info!(tick_ms = tick.as_millis(), kinds = ?jobs.kinds(), "worker started");
    let mut interval = tokio::time::interval(tick);
    // "List on Ever Now" drift repair: every live link is re-pushed at least every 15 minutes
    // (integrations §1.5); the first sweep runs at start.
    let mut last_sweep: Option<std::time::Instant> = None;
    // the queue depth gauge is read every 30 s (ops_job has no index for it; a scan per tick is waste)
    let mut last_depth: Option<std::time::Instant> = None;
    // unconfirmed provider applications whose link expired are purged hourly
    let mut last_purge: Option<std::time::Instant> = None;
    // Ever One's events by cursor (the pull half of their delivery, api-spec §8A), every 30 s
    let mut last_pull: Option<std::time::Instant> = None;
    // the gateway's raw deliveries and connect states past their lifetimes, every 5 minutes (the first at start)
    let mut last_gateway_sweep: Option<std::time::Instant> = None;
    // purchases in: every linked seller workspace's events are replayed from its cursor (the first at start), so
    // a sale whose delivery was missed still becomes an engagement
    let mut last_catch_up: Option<std::time::Instant> = None;
    // every price Ever Ops shows is read from Ever Now: the linked accounts' listings, hourly (the first at start)
    let mut last_read_back: Option<std::time::Instant> = None;
    // open offboarding records move on as their machines are destroyed and their retention ends: every 5 minutes
    let mut last_offboarding: Option<std::time::Instant> = None;
    // Ever Now's two passes ask a remote service, account by account: each runs as its own task with a time
    // limit, never on this loop (a slow Ever Now must not stop jobs from being claimed), and is not started
    // again while the earlier one still runs
    let catching_up = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reading_back = Arc::new(std::sync::atomic::AtomicBool::new(false));
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            () = &mut shutdown => break,
            _ = interval.tick() => {
                health.ticks.fetch_add(1, Ordering::Relaxed);
                if let Err(err) = ever_ops_db::ping(&sys).await {
                    health.db_failures.fetch_add(1, Ordering::Relaxed);
                    tracing::warn!(error = %err, "worker database probe failed");
                    continue;
                }
                if last_depth.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
                    match metrics::queued_by_kind(&sys).await {
                        Ok(q) => health.metrics.set_queued(q),
                        Err(err) => tracing::warn!(error = %err, "worker queue depth read failed"),
                    }
                    last_depth = Some(std::time::Instant::now());
                }
                if last_purge.is_none_or(|t| t.elapsed() >= Duration::from_hours(1)) {
                    purge_unconfirmed_applications(&sys).await;
                    last_purge = Some(std::time::Instant::now());
                }
                if last_gateway_sweep.is_none_or(|t| t.elapsed() >= Duration::from_mins(5)) {
                    sweep_gateway(&sys).await;
                    last_gateway_sweep = Some(std::time::Instant::now());
                }
                if jobs.evernow.as_ref().is_some_and(|now| now.push)
                    && last_sweep.is_none_or(|t| t.elapsed() >= Duration::from_mins(15))
                {
                    match ever_ops_domain_catalog::evernow::sweep(&sys).await {
                        Ok(n) => tracing::debug!(queued = n, "Ever Now sweep"),
                        Err(err) => tracing::warn!(error = %err, "Ever Now sweep failed"),
                    }
                    last_sweep = Some(std::time::Instant::now());
                }
                if last_offboarding.is_none_or(|t| t.elapsed() >= Duration::from_mins(5)) {
                    let (open, closed) =
                        ever_ops_domain_engagements::offboarding::advance_open(&sys, &jobs.brand)
                            .await;
                    if open > 0 {
                        tracing::debug!(open, closed, "offboarding pass");
                    }
                    last_offboarding = Some(std::time::Instant::now());
                }
                if let Some(c) = &jobs.evernow
                    && last_catch_up.is_none_or(|t| t.elapsed() >= c.catch_up_every)
                {
                    let (s, j) = (sys.clone(), jobs.clone());
                    let pass = async move { jobs::catch_up_ever_now(&s, &j).await };
                    if spawn_ever_now_pass(&catching_up, "catch-up", pass) {
                        last_catch_up = Some(std::time::Instant::now());
                    }
                }
                if let Some(c) = &jobs.evernow
                    && last_read_back.is_none_or(|t| t.elapsed() >= c.read_back_every)
                {
                    let (s, j) = (sys.clone(), jobs.clone());
                    let pass = async move { jobs::read_back_ever_now(&s, &j).await };
                    if spawn_ever_now_pass(&reading_back, "read-back", pass) {
                        last_read_back = Some(std::time::Instant::now());
                    }
                }
                if let Some(p) = &jobs.provisioner
                    && last_pull.is_none_or(|t| t.elapsed() >= jobs.events_pull_every)
                {
                    pull_ever_one(&sys, &health, p.as_ref()).await;
                    last_pull = Some(std::time::Instant::now());
                }
                match jobs::run_due_measured(&sys, &jobs, 50, &health.metrics).await {
                    Ok(n) => {
                        health.jobs_run.fetch_add(n as u64, Ordering::Relaxed);
                    }
                    Err(err) => tracing::warn!(error = %err, "worker job queue failed"),
                }
            }
        }
    }
    tracing::info!("worker stopped");
}
