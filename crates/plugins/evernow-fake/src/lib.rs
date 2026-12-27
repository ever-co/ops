// SPDX-License-Identifier: Apache-2.0
//! `evernow-fake`: Ever Now's seller-workspace API in memory (testing-strategy §9).
//!
//! Slots are registered with a minute pool; usage reports draw them down, are idempotent per
//! slot, day and revision, and are rejected when they exceed the pool. Built from the
//! contract shapes; `contract-evernow` replays Ever Now's published fixtures against the real API.

pub mod server;

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use ever_ops_evernow_api::{EverNowError, SellerWorkspace, UsageAck, UsageReport};
use ever_ops_plugin_api::Plugin;

#[derive(Debug, Default)]
struct State {
    pools: HashMap<String, u32>,
    // (slot, day) → (revision, minutes, report id)
    reports: HashMap<(String, String), (u32, u32, String)>,
    next_id: u64,
}

/// The in-memory seller workspace.
#[derive(Debug, Default)]
pub struct FakeSellerWorkspace {
    state: Mutex<State>,
}

impl FakeSellerWorkspace {
    /// An empty workspace.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a sold slot with its minute pool (e.g. a trial: 240 minutes).
    pub fn sell_slot(&self, slot_id: &str, pool_minutes: u32) {
        if let Ok(mut s) = self.state.lock() {
            s.pools.insert(slot_id.to_owned(), pool_minutes);
        }
    }

    /// Minutes used on a slot across its latest revisions.
    #[must_use]
    pub fn used_minutes(&self, slot_id: &str) -> u32 {
        self.state.lock().map_or(0, |s| {
            s.reports
                .iter()
                .filter(|((slot, _), _)| slot == slot_id)
                .map(|(_, (_, minutes, _))| *minutes)
                .sum()
        })
    }
}

impl Plugin for FakeSellerWorkspace {
    fn id(&self) -> &'static str {
        "evernow-fake"
    }
}

#[async_trait]
impl SellerWorkspace for FakeSellerWorkspace {
    async fn post_usage_report(&self, report: UsageReport) -> Result<UsageAck, EverNowError> {
        let mut s = self
            .state
            .lock()
            .map_err(|e| EverNowError::Unavailable(e.to_string()))?;
        let Some(pool) = s.pools.get(&report.slot_id).copied() else {
            return Err(EverNowError::Rejected(format!(
                "unknown slot {}",
                report.slot_id
            )));
        };
        let key = (report.slot_id.clone(), report.day.clone());
        if let Some((revision, minutes, id)) = s.reports.get(&key).cloned() {
            if revision == report.revision {
                return if minutes == report.minutes {
                    Ok(UsageAck {
                        report_id: id,
                        duplicate: true,
                    })
                } else {
                    Err(EverNowError::Rejected(
                        "same revision, different minutes".to_owned(),
                    ))
                };
            }
            if report.revision < revision {
                return Err(EverNowError::Rejected("stale revision".to_owned()));
            }
        }
        let other_days: u32 = s
            .reports
            .iter()
            .filter(|((slot, day), _)| *slot == report.slot_id && *day != report.day)
            .map(|(_, (_, minutes, _))| *minutes)
            .sum();
        if other_days.saturating_add(report.minutes) > pool {
            return Err(EverNowError::Rejected("minutes exceed the pool".to_owned()));
        }
        s.next_id += 1;
        let id = format!("ur_{}", s.next_id);
        s.reports
            .insert(key, (report.revision, report.minutes, id.clone()));
        Ok(UsageAck {
            report_id: id,
            duplicate: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(day: &str, minutes: u32, revision: u32) -> UsageReport {
        UsageReport {
            slot_id: "slot-1".to_owned(),
            day: day.to_owned(),
            minutes,
            revision,
        }
    }

    #[tokio::test]
    async fn reports_are_idempotent_revisable_and_bounded() {
        let now = FakeSellerWorkspace::new();
        now.sell_slot("slot-1", 240);
        let first = now.post_usage_report(report("2026-11-02", 120, 1)).await;
        assert!(matches!(
            first,
            Ok(UsageAck {
                duplicate: false,
                ..
            })
        ));
        let again = now.post_usage_report(report("2026-11-02", 120, 1)).await;
        assert!(matches!(
            again,
            Ok(UsageAck {
                duplicate: true,
                ..
            })
        ));
        let corrected = now.post_usage_report(report("2026-11-02", 126, 2)).await;
        assert!(corrected.is_ok());
        assert_eq!(now.used_minutes("slot-1"), 126);
        let too_much = now.post_usage_report(report("2026-11-03", 120, 1)).await;
        assert!(matches!(too_much, Err(EverNowError::Rejected(_))));
        let unknown = now
            .post_usage_report(UsageReport {
                slot_id: "nope".to_owned(),
                day: "2026-11-02".to_owned(),
                minutes: 6,
                revision: 1,
            })
            .await;
        assert!(matches!(unknown, Err(EverNowError::Rejected(_))));
    }
}
