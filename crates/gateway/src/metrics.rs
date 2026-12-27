// SPDX-License-Identifier: Apache-2.0
//! The gateway's metrics (observability-spec §2.1, prefix `ever_ops_gw_`): `ever_ops_gw_inbound_requests_total` (tool,
//! result), `ever_ops_gw_events_total` (channel_kind, kind), `ever_ops_gw_degraded_mode` (component = `valkey`: 1 while the router
//! polls Postgres because Valkey is down). Label values come from closed sets in code, never from a request.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use ever_ops_core::metrics::header;

/// The gateway's counters and gauges.
#[derive(Debug, Default)]
pub struct GatewayMetrics {
    inbound: Mutex<BTreeMap<(&'static str, &'static str), u64>>,
    events: Mutex<BTreeMap<(&'static str, &'static str), u64>>,
    valkey_degraded: AtomicBool,
}

impl GatewayMetrics {
    /// One delivery from a tool and what became of it.
    pub fn inbound(&self, tool: &'static str, result: &'static str) {
        if let Ok(mut m) = self.inbound.lock() {
            *m.entry((tool, result)).or_default() += 1;
        }
    }

    /// One stored event.
    pub fn event(&self, channel_kind: &'static str, kind: &'static str) {
        if let Ok(mut m) = self.events.lock() {
            *m.entry((channel_kind, kind)).or_default() += 1;
        }
    }

    /// Whether the router is on the Postgres poll because Valkey is down.
    pub fn set_valkey_degraded(&self, degraded: bool) {
        self.valkey_degraded.store(degraded, Ordering::Relaxed);
    }

    /// The Prometheus text exposition.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::new();
        header(
            &mut out,
            "ever_ops_gw_inbound_requests_total",
            "counter",
            "Tool deliveries to the gateway, by tool and result.",
        );
        if let Ok(m) = self.inbound.lock() {
            for ((tool, result), n) in m.iter() {
                let _ = writeln!(
                    out,
                    "ever_ops_gw_inbound_requests_total{{tool=\"{tool}\",result=\"{result}\"}} {n}"
                );
            }
        }
        header(
            &mut out,
            "ever_ops_gw_events_total",
            "counter",
            "Events stored by the gateway, by channel kind and event kind.",
        );
        if let Ok(m) = self.events.lock() {
            for ((channel, kind), n) in m.iter() {
                let _ = writeln!(
                    out,
                    "ever_ops_gw_events_total{{channel_kind=\"{channel}\",kind=\"{kind}\"}} {n}"
                );
            }
        }
        header(
            &mut out,
            "ever_ops_gw_degraded_mode",
            "gauge",
            "1 while a gateway dependency is down and its fallback serves (component=valkey: the Postgres poll).",
        );
        let _ = writeln!(
            out,
            "ever_ops_gw_degraded_mode{{component=\"valkey\"}} {}",
            u8::from(self.valkey_degraded.load(Ordering::Relaxed))
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_registry_names() {
        let m = GatewayMetrics::default();
        m.inbound("linear", "stored");
        m.event("tracker", "tracker.issue_assigned");
        m.set_valkey_degraded(true);
        let text = m.render();
        assert!(
            text.contains(
                "ever_ops_gw_inbound_requests_total{tool=\"linear\",result=\"stored\"} 1"
            )
        );
        assert!(text.contains(
            "ever_ops_gw_events_total{channel_kind=\"tracker\",kind=\"tracker.issue_assigned\"} 1"
        ));
        assert!(text.contains("ever_ops_gw_degraded_mode{component=\"valkey\"} 1"));
    }
}
