// SPDX-License-Identifier: Apache-2.0
//! Prometheus text exposition helpers for the observability-spec §2 registry (no client library: the
//! roles keep a few counters and histograms in memory and render them on `/metrics`).

use std::fmt::Write as _;

/// The histogram buckets every Ever Ops duration uses, in seconds (requests, jobs, lags).
pub const BUCKETS: [f64; 13] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0,
];

/// One histogram series (one label set).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Histogram {
    buckets: [u64; BUCKETS.len()],
    count: u64,
    sum: f64,
}

impl Histogram {
    /// Records one observation in seconds.
    pub fn observe(&mut self, seconds: f64) {
        let v = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        for (b, le) in self.buckets.iter_mut().zip(BUCKETS.iter()) {
            if v <= *le {
                *b += 1;
            }
        }
        self.count += 1;
        self.sum += v;
    }

    /// Observations so far.
    #[must_use]
    pub const fn count(&self) -> u64 {
        self.count
    }

    /// Appends the `_bucket` (cumulative), `_sum` and `_count` lines of `name` with `labels`
    /// (`a="x",b="y"`, or empty).
    pub fn render(&self, out: &mut String, name: &str, labels: &str) {
        let sep = if labels.is_empty() { "" } else { "," };
        for (le, n) in BUCKETS.iter().zip(self.buckets.iter()) {
            let _ = writeln!(out, "{name}_bucket{{{labels}{sep}le=\"{le}\"}} {n}");
        }
        let _ = writeln!(
            out,
            "{name}_bucket{{{labels}{sep}le=\"+Inf\"}} {}",
            self.count
        );
        let braces = if labels.is_empty() {
            String::new()
        } else {
            format!("{{{labels}}}")
        };
        let _ = writeln!(out, "{name}_sum{braces} {}", self.sum);
        let _ = writeln!(out, "{name}_count{braces} {}", self.count);
    }
}

/// The `# HELP` and `# TYPE` lines of a metric.
pub fn header(out: &mut String, name: &str, kind: &str, help: &str) {
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} {kind}");
}

/// A label value as the exposition format wants it (`\`, `"` and newlines escaped).
#[must_use]
pub fn label(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn histogram_buckets_are_cumulative_with_sum_and_count() {
        let mut h = Histogram::default();
        h.observe(0.02);
        h.observe(0.3);
        h.observe(120.0);
        let mut out = String::new();
        h.render(&mut out, "ever_ops_x_seconds", "kind=\"a\"");
        assert!(out.contains("ever_ops_x_seconds_bucket{kind=\"a\",le=\"0.025\"} 1\n"));
        assert!(out.contains("ever_ops_x_seconds_bucket{kind=\"a\",le=\"0.5\"} 2\n"));
        assert!(out.contains("ever_ops_x_seconds_bucket{kind=\"a\",le=\"60\"} 2\n"));
        assert!(out.contains("ever_ops_x_seconds_bucket{kind=\"a\",le=\"+Inf\"} 3\n"));
        assert!(out.contains("ever_ops_x_seconds_count{kind=\"a\"} 3\n"));
        let mut bare = String::new();
        Histogram::default().render(&mut bare, "ever_ops_y_seconds", "");
        assert!(
            bare.contains("ever_ops_y_seconds_bucket{le=\"+Inf\"} 0\n")
                && bare.contains("ever_ops_y_seconds_sum 0\n")
        );
        assert_eq!(label("a\"b\\c"), "a\\\"b\\\\c");
    }
}
