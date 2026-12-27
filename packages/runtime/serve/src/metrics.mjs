// SPDX-License-Identifier: Apache-2.0
// The web servers' metrics from the observability-spec §2.1 registry, rendered on their own metrics
// port (`EVER_OPS_WEB_METRICS_PORT` 9091 / `EVER_OPS_ADMIN_METRICS_PORT` 9092):
//   ever_ops_web_ttfb_seconds{route_group}            histogram — public | app | console | provider | admin
//   ever_ops_glitchtip_events_forwarded_total{app}    counter   — browser events the /_errors tunnel delivered
//   ever_ops_glitchtip_up{app}                        gauge     — 1 while deliveries succeed (only with a DSN)

/** The buckets every Ever Ops duration uses, in seconds (crates/core/src/metrics.rs). */
export const BUCKETS = [0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10, 30, 60];

/** The closed `route_group` set of `ever_ops_web_ttfb_seconds`. */
export function routeGroup(kind, path) {
  if (kind === "admin") return "admin";
  if (path === "/provider" || path.startsWith("/provider/")) return "provider";
  if (path === "/console" || path.startsWith("/console/")) return "console";
  if (path === "/" || path.startsWith("/auth/") || path === "/sign-in") return "public";
  return "app";
}

export function createMetrics({ app, glitchtip }) {
  const ttfb = new Map();
  let forwarded = 0;
  let up = glitchtip ? 1 : null;
  return {
    ttfb(group, seconds) {
      let h = ttfb.get(group);
      if (!h) {
        h = { buckets: BUCKETS.map(() => 0), count: 0, sum: 0 };
        ttfb.set(group, h);
      }
      const v = Number.isFinite(seconds) && seconds > 0 ? seconds : 0;
      for (const [i, le] of BUCKETS.entries()) if (v <= le) h.buckets[i] += 1;
      h.count += 1;
      h.sum += v;
    },
    /** One tunnel delivery: `status` = GlitchTip's HTTP status, or 0 when it could not be reached. Only a
     * network failure or a 5xx marks GlitchTip down — a 4xx is the sender's fault (anyone can post junk). */
    delivered(status) {
      if (status >= 200 && status < 300) forwarded += 1;
      if (up !== null && (status === 0 || status >= 500)) up = 0;
      else if (up !== null && status >= 200 && status < 300) up = 1;
    },
    render() {
      const out = [
        "# HELP ever_ops_web_ttfb_seconds Time to the first byte of server-rendered pages, by route group.",
        "# TYPE ever_ops_web_ttfb_seconds histogram",
      ];
      for (const [group, h] of [...ttfb.entries()].sort()) {
        for (const [i, le] of BUCKETS.entries())
          out.push(`ever_ops_web_ttfb_seconds_bucket{route_group="${group}",le="${le}"} ${h.buckets[i]}`);
        out.push(`ever_ops_web_ttfb_seconds_bucket{route_group="${group}",le="+Inf"} ${h.count}`);
        out.push(`ever_ops_web_ttfb_seconds_sum{route_group="${group}"} ${h.sum}`);
        out.push(`ever_ops_web_ttfb_seconds_count{route_group="${group}"} ${h.count}`);
      }
      out.push(
        "# HELP ever_ops_glitchtip_events_forwarded_total Browser error events the /_errors tunnel delivered to GlitchTip.",
        "# TYPE ever_ops_glitchtip_events_forwarded_total counter",
        `ever_ops_glitchtip_events_forwarded_total{app="${app}"} ${forwarded}`,
      );
      if (up !== null) {
        out.push(
          "# HELP ever_ops_glitchtip_up 1 while deliveries to GlitchTip succeed.",
          "# TYPE ever_ops_glitchtip_up gauge",
          `ever_ops_glitchtip_up{app="${app}"} ${up}`,
        );
      }
      return `${out.join("\n")}\n`;
    },
  };
}
