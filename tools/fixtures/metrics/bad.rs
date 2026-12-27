// SPDX-License-Identifier: Apache-2.0
// Known-bad control for tools/check-metrics.mjs: all three metrics below MUST be reported.
fn render(out: &mut String) {
    out.push_str("# TYPE ever_ops_not_in_the_registry_total counter\n");
    header(&mut out, "ever_ops_jobs_total", "gauge", "the registry says counter");
    let _ = writeln!(out, "ever_ops_typo_seconds_count{{kind=\"x\"}} 1");
}
