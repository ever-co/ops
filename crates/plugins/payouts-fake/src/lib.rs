// SPDX-License-Identifier: Apache-2.0
//! `payouts-fake`: the provider payout rail in memory (testing-strategy §9).
//!
//! Transfers are idempotent by key; providers without an account and non-positive amounts are
//! refused, like the real rail. There is no buyer-payment method here, by design.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use async_trait::async_trait;
use ever_ops_payouts_api::{PayoutError, PayoutRail, TransferReceipt, TransferRequest};
use ever_ops_plugin_api::Plugin;
use uuid::Uuid;

#[derive(Debug, Default)]
struct State {
    accounts: HashSet<Uuid>,
    transfers: HashMap<String, TransferReceipt>,
}

/// The in-memory payout rail.
#[derive(Debug, Default)]
pub struct FakePayoutRail {
    state: Mutex<State>,
}

impl FakePayoutRail {
    /// A rail with no provider accounts.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Links a verified payout account for a provider.
    pub fn link_account(&self, provider_id: Uuid) {
        if let Ok(mut s) = self.state.lock() {
            s.accounts.insert(provider_id);
        }
    }

    /// Total cents transferred.
    #[must_use]
    pub fn total_cents(&self) -> i64 {
        self.state
            .lock()
            .map_or(0, |s| s.transfers.values().map(|r| r.amount_cents).sum())
    }
}

impl Plugin for FakePayoutRail {
    fn id(&self) -> &'static str {
        "payouts-fake"
    }
}

#[async_trait]
impl PayoutRail for FakePayoutRail {
    fn rail(&self) -> &'static str {
        "fake"
    }

    async fn transfer(&self, req: TransferRequest) -> Result<TransferReceipt, PayoutError> {
        let mut s = self
            .state
            .lock()
            .map_err(|e| PayoutError::Rail(e.to_string()))?;
        if let Some(done) = s.transfers.get(&req.idempotency_key) {
            return Ok(done.clone());
        }
        if req.amount_cents <= 0 {
            return Err(PayoutError::InvalidAmount(req.amount_cents));
        }
        if !s.accounts.contains(&req.provider_id) {
            return Err(PayoutError::NoAccount(req.provider_id));
        }
        let receipt = TransferReceipt {
            rail_ref: format!("tr_fake_{}", s.transfers.len() + 1),
            amount_cents: req.amount_cents,
        };
        s.transfers.insert(req.idempotency_key, receipt.clone());
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn transfers_once_and_refuses_bad_requests() {
        let rail = FakePayoutRail::new();
        let provider = Uuid::now_v7();
        let req = |key: &str, cents: i64| TransferRequest {
            idempotency_key: key.to_owned(),
            provider_id: provider,
            amount_cents: cents,
        };
        assert_eq!(
            rail.transfer(req("ps-1", 5_000)).await,
            Err(PayoutError::NoAccount(provider))
        );
        rail.link_account(provider);
        let first = rail.transfer(req("ps-1", 5_000)).await;
        let replay = rail.transfer(req("ps-1", 5_000)).await;
        assert_eq!(first, replay);
        assert_eq!(rail.total_cents(), 5_000);
        assert_eq!(
            rail.transfer(req("ps-2", 0)).await,
            Err(PayoutError::InvalidAmount(0))
        );
    }
}
