// SPDX-License-Identifier: Apache-2.0
//! The worker's metrics from the observability-spec §2.1 registry ("Worker"): `ever_ops_jobs_total` (kind,
//! outcome = `ok` | `failed` — a failed attempt, retried later or parked), `ever_ops_job_duration_seconds` (kind) and `ever_ops_jobs_queued` (kind:
//! due or waiting jobs, neither done nor parked). `ever_ops_outbox_lag_seconds` is not emitted: the
//! outbox dispatcher is not built, so the lag would only grow. `ever_ops_ever_one_event_pulls_total`
//! (stream, outcome = `ok` | `busy` | `reset` | `failed`) counts the pulls of Ever One's event streams: a stream that only
//! fails is the signal that events stopped arriving.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;

use ever_ops_core::metrics::{Histogram, header, label};
use sqlx::{PgPool, Row};

/// The closed outcome set of `ever_ops_jobs_total`.
pub const OUTCOMES: [&str; 2] = ["ok", "failed"];

/// The worker's counters, histograms and gauges.
#[derive(Debug, Default)]
pub struct WorkerMetrics {
    jobs: Mutex<BTreeMap<(String, &'static str), u64>>,
    durations: Mutex<BTreeMap<String, Histogram>>,
    queued: Mutex<BTreeMap<String, i64>>,
    pulls: Mutex<BTreeMap<(&'static str, &'static str), u64>>,
}

impl WorkerMetrics {
    /// One job run to its outcome (`ok` or `failed`) in `seconds`.
    pub fn job(&self, kind: &str, outcome: &'static str, seconds: f64) {
        if let Ok(mut m) = self.jobs.lock() {
            *m.entry((kind.to_owned(), outcome)).or_default() += 1;
        }
        if let Ok(mut m) = self.durations.lock() {
            m.entry(kind.to_owned()).or_default().observe(seconds);
        }
    }

    /// One pull of an Ever One event stream.
    pub fn pull(&self, stream: &'static str, outcome: &'static str) {
        if let Ok(mut m) = self.pulls.lock() {
            *m.entry((stream, outcome)).or_default() += 1;
        }
    }

    /// The queue depth per kind; a kind seen before and absent now reads `0` (a gauge never vanishes).
    pub fn set_queued(&self, now: BTreeMap<String, i64>) {
        if let Ok(mut m) = self.queued.lock() {
            for v in m.values_mut() {
                *v = 0;
            }
            m.extend(now);
        }
    }

    /// The Prometheus text exposition.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::new();
        header(
            &mut out,
            "ever_ops_ever_one_event_pulls_total",
            "counter",
            "Pulls of Ever One's event streams, by stream and outcome (ok, busy, reset, failed).",
        );
        if let Ok(m) = self.pulls.lock() {
            for ((stream, outcome), n) in m.iter() {
                let _ = writeln!(
                    out,
                    "ever_ops_ever_one_event_pulls_total{{stream=\"{stream}\",outcome=\"{outcome}\"}} {n}"
                );
            }
        }
        header(
            &mut out,
            "ever_ops_jobs_total",
            "counter",
            "Worker jobs run, by kind and outcome (ok, failed).",
        );
        if let Ok(m) = self.jobs.lock() {
            for ((kind, outcome), n) in m.iter() {
                let _ = writeln!(
                    out,
                    "ever_ops_jobs_total{{kind=\"{}\",outcome=\"{outcome}\"}} {n}",
                    label(kind)
                );
            }
        }
        header(
            &mut out,
            "ever_ops_job_duration_seconds",
            "histogram",
            "Time one worker job took, by kind.",
        );
        if let Ok(m) = self.durations.lock() {
            for (kind, h) in m.iter() {
                h.render(
                    &mut out,
                    "ever_ops_job_duration_seconds",
                    &format!("kind=\"{}\"", label(kind)),
                );
            }
        }
        header(
            &mut out,
            "ever_ops_jobs_queued",
            "gauge",
            "Jobs neither done nor parked, by kind.",
        );
        if let Ok(m) = self.queued.lock() {
            for (kind, n) in m.iter() {
                let _ = writeln!(out, "ever_ops_jobs_queued{{kind=\"{}\"}} {n}", label(kind));
            }
        }
        out
    }
}

/// Jobs neither done nor parked, by kind (system pool; `ops_job` carries no tenant key).
///
/// # Errors
/// Database failures.
pub async fn queued_by_kind(sys: &PgPool) -> Result<BTreeMap<String, i64>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT kind, count(*) AS n FROM ops_job WHERE completed_at IS NULL AND parked_at IS NULL GROUP BY kind",
    )
    .fetch_all(sys)
    .await?;
    rows.iter()
        .map(|r| Ok((r.try_get::<String, _>("kind")?, r.try_get::<i64, _>("n")?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_registry_names_with_closed_outcomes() {
        let m = WorkerMetrics::default();
        m.job("instance.provision", "failed", 0.2);
        m.job("instance.provision", "ok", 0.03);
        m.set_queued(BTreeMap::from([("instance.provision".to_owned(), 2)]));
        m.set_queued(BTreeMap::new());
        let text = m.render();
        assert!(
            text.contains("ever_ops_jobs_total{kind=\"instance.provision\",outcome=\"failed\"} 1")
        );
        assert!(
            text.contains("ever_ops_job_duration_seconds_count{kind=\"instance.provision\"} 2")
        );
        assert!(
            text.contains("ever_ops_jobs_queued{kind=\"instance.provision\"} 0"),
            "{text}"
        );
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            assert!(
                line.starts_with("ever_ops_job"),
                "{line} is not a registry name"
            );
        }
    }
}
