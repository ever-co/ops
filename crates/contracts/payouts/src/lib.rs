// SPDX-License-Identifier: Apache-2.0
//! The payout rail contract (tier T1), skeleton.
//!
//! Ever Ops takes no buyer payments (Now-vs-Ops boundary): its only money movement is paying
//! providers what Ever Now settled, minus Ever One usage at cost. This seam is that one movement —
//! a transfer to a provider's payout account. `payouts-stripe-connect` (hosted, flag
//! `payouts.stripe_connect`) and `payouts-fake` (tests) implement it.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// One transfer to one provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferRequest {
    /// Idempotency key (the payout statement id): the same key never pays twice.
    pub idempotency_key: String,
    /// The provider being paid.
    pub provider_id: Uuid,
    /// Amount in US cents (never minutes).
    pub amount_cents: i64,
}

/// The rail's receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferReceipt {
    /// The rail's transfer id.
    pub rail_ref: String,
    /// Echo of the amount.
    pub amount_cents: i64,
}

/// Payout errors.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PayoutError {
    /// The provider has no verified payout account.
    #[error("provider {0} has no payout account")]
    NoAccount(Uuid),
    /// A non-positive amount.
    #[error("amount must be positive, got {0}")]
    InvalidAmount(i64),
    /// Rail failure.
    #[error("payout rail failed: {0}")]
    Rail(String),
}

/// A provider payout rail.
#[async_trait]
pub trait PayoutRail: Send + Sync {
    /// The rail name (`stripe_connect`, `fake`).
    fn rail(&self) -> &'static str;

    /// Transfers money to a provider, idempotently.
    async fn transfer(&self, req: TransferRequest) -> Result<TransferReceipt, PayoutError>;
}
