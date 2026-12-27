// SPDX-License-Identifier: Apache-2.0
//! Prometheus counters from the observability-spec §2 registry (the one list; names are the
//! contract): `ever_ops_http_requests_total`, `ever_ops_http_request_duration_seconds`, `ever_ops_signins_total`,
//! `ever_ops_form_submissions_total`.
//! Labels are closed sets; the route label is the matched route template, never the raw path.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;

use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use ever_ops_core::metrics::Histogram;

/// The counters.
#[derive(Debug, Default)]
pub struct Metrics {
    http: Mutex<BTreeMap<(String, String, u16), u64>>,
    durations: Mutex<BTreeMap<(String, String, u16), Histogram>>,
    signins: Mutex<BTreeMap<(&'static str, &'static str), u64>>,
    forms: Mutex<BTreeMap<(&'static str, &'static str), u64>>,
}

impl Metrics {
    /// `ever_ops_signins_total{issuer, outcome}`.
    pub fn signin(&self, issuer: &'static str, outcome: &'static str) {
        if let Ok(mut m) = self.signins.lock() {
            *m.entry((issuer, outcome)).or_default() += 1;
        }
    }

    /// `ever_ops_form_submissions_total{form, outcome}` (outcome: accepted | honeypot | rate_limited | unverified).
    pub fn form(&self, form: &'static str, outcome: &'static str) {
        if let Ok(mut m) = self.forms.lock() {
            *m.entry((form, outcome)).or_default() += 1;
        }
    }

    fn http(&self, route: String, method: String, status: u16, seconds: f64) {
        if let Ok(mut m) = self.durations.lock() {
            m.entry((route.clone(), method.clone(), status))
                .or_default()
                .observe(seconds);
        }
        if let Ok(mut m) = self.http.lock() {
            *m.entry((route, method, status)).or_default() += 1;
        }
    }

    /// The Prometheus text exposition.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(
            "# HELP ever_ops_http_requests_total HTTP requests served by the Rust roles.\n",
        );
        out.push_str("# TYPE ever_ops_http_requests_total counter\n");
        if let Ok(m) = self.http.lock() {
            for ((route, method, status), n) in m.iter() {
                let _ = writeln!(
                    out,
                    "ever_ops_http_requests_total{{route=\"{route}\",method=\"{method}\",status=\"{status}\"}} {n}"
                );
            }
        }
        ever_ops_core::metrics::header(
            &mut out,
            "ever_ops_http_request_duration_seconds",
            "histogram",
            "Time to answer, by route template, method and status.",
        );
        if let Ok(m) = self.durations.lock() {
            for ((route, method, status), h) in m.iter() {
                h.render(
                    &mut out,
                    "ever_ops_http_request_duration_seconds",
                    &format!("route=\"{route}\",method=\"{method}\",status=\"{status}\""),
                );
            }
        }
        out.push_str("# HELP ever_ops_signins_total Sign-ins by issuer and outcome.\n");
        out.push_str("# TYPE ever_ops_signins_total counter\n");
        if let Ok(m) = self.signins.lock() {
            for ((issuer, outcome), n) in m.iter() {
                let _ = writeln!(
                    out,
                    "ever_ops_signins_total{{issuer=\"{issuer}\",outcome=\"{outcome}\"}} {n}"
                );
            }
        }
        out.push_str(
            "# HELP ever_ops_form_submissions_total Public form submissions by outcome.\n",
        );
        out.push_str("# TYPE ever_ops_form_submissions_total counter\n");
        if let Ok(m) = self.forms.lock() {
            for ((form, outcome), n) in m.iter() {
                let _ = writeln!(
                    out,
                    "ever_ops_form_submissions_total{{form=\"{form}\",outcome=\"{outcome}\"}} {n}"
                );
            }
        }
        out
    }
}

/// Middleware counting every request by route template, method and status.
pub(crate) async fn count(
    State(metrics): State<std::sync::Arc<Metrics>>,
    req: Request,
    next: Next,
) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_owned(), |p| p.as_str().to_owned());
    // a closed set: an extension method never makes a new series
    let method = match req.method().as_str() {
        m @ ("GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS") => m,
        _ => "other",
    }
    .to_owned();
    let started = std::time::Instant::now();
    let res = next.run(req).await;
    metrics.http(
        route,
        method,
        res.status().as_u16(),
        started.elapsed().as_secs_f64(),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_registry_names_only() {
        let m = Metrics::default();
        m.signin("magic_link", "success");
        m.form("sign_in", "honeypot");
        m.http("/v1/me".to_owned(), "GET".to_owned(), 401, 0.004);
        let text = m.render();
        assert!(
            text.contains("ever_ops_signins_total{issuer=\"magic_link\",outcome=\"success\"} 1")
        );
        assert!(
            text.contains(
                "ever_ops_form_submissions_total{form=\"sign_in\",outcome=\"honeypot\"} 1"
            )
        );
        assert!(text.contains(
            "ever_ops_http_requests_total{route=\"/v1/me\",method=\"GET\",status=\"401\"} 1"
        ));
        assert!(text.contains(
            "ever_ops_http_request_duration_seconds_bucket{route=\"/v1/me\",method=\"GET\",status=\"401\",le=\"0.005\"} 1"
        ));
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            assert!(
                line.starts_with("ever_ops_"),
                "{line} is not a registry name"
            );
        }
    }
}
