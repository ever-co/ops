// SPDX-License-Identifier: Apache-2.0
//! The provider's money side, read-only (api-spec §5A.6): its ledger balance and its payout
//! statements. These are **provider** statements — what the channels paid for the provider's work,
//! passed through (the channel's seller fee the provider bears, trial verification fees in full,
//! Ever One usage at cost); there is no buyer price and no Ever Ops fee anywhere.
//!
//! The ledger is double-entry and append-only (`crates/db` migration `core_ledger`); a provider's
//! balances are the sums of its `provider:payable:<id>`, `provider:holdback:<id>` and
//! `provider:receivable:<id>` accounts (liabilities are credit balances, shown positive).

use serde::Serialize;
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

/// `GET /v1/provider/{p}/balance`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProviderBalance {
    /// `USD` (every recorded amount is USD; EUR is display only).
    pub currency: String,
    /// Owed to the provider now (minor units).
    pub payable_minor: i64,
    /// Held back (the same holdback for every provider).
    pub holdback_minor: i64,
    /// Owed by the provider (Ever One usage at cost not yet netted).
    pub receivable_minor: i64,
    /// The newest payout statement's period (`YYYY-MM`), if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_period: Option<String>,
}

/// The provider's balances from the ledger (system pool; the ledger is the worker's).
pub async fn balance(
    sys: &mut PgConnection,
    provider: Uuid,
) -> Result<ProviderBalance, sqlx::Error> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT a.key, a.kind, coalesce(sum(p.amount_minor), 0)::bigint FROM ledger_account a \
         LEFT JOIN ledger_posting p ON p.account_id = a.id \
         WHERE a.provider_id = $1 AND a.currency = 'USD' \
           AND a.key IN ('provider:payable:' || $1::text, 'provider:holdback:' || $1::text, \
                         'provider:receivable:' || $1::text) \
         GROUP BY a.key, a.kind",
    )
    .bind(provider)
    .fetch_all(&mut *sys)
    .await?;
    let of = |prefix: &str| {
        rows.iter()
            .find(|(k, _, _)| k.starts_with(prefix))
            .map_or(
                0,
                |(_, kind, sum)| if kind == "liability" { -sum } else { *sum },
            )
    };
    let last_period: Option<String> = sqlx::query_scalar(
        "SELECT max(period)::text FROM payout_statements WHERE provider_id = $1",
    )
    .bind(provider)
    .fetch_one(&mut *sys)
    .await?;
    Ok(ProviderBalance {
        currency: "USD".to_owned(),
        payable_minor: of("provider:payable:"),
        holdback_minor: of("provider:holdback:"),
        receivable_minor: of("provider:receivable:"),
        last_period,
    })
}

/// A payout statement (billing spec §13.6): numbers from the ledger, minor units.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct PayoutStatement {
    /// Id.
    pub id: Uuid,
    /// `YYYY-MM`.
    pub period: String,
    /// `draft` | `approved` | `processing` | `paid` | `failed` | `held` | `rolled_over` |
    /// `informational` (self-hosted: Ever Now pays the workspace owner directly).
    pub status: String,
    /// `USD`.
    pub currency: String,
    /// Payable at the period's start.
    pub opening_payable_minor: i64,
    /// Gross value of Ever Now sales at the price paid.
    pub gross_ever_now_minor: i64,
    /// Gross value of Ever Works sales.
    pub gross_everworks_minor: i64,
    /// Pass-through: the channel's seller fee the provider bears (Ever Now's, and the same on Ever
    /// Works) — never an Ever Ops fee.
    pub channel_fees_minor: i64,
    /// Pass-through: trial verification fees, in full.
    pub trial_fees_minor: i64,
    /// Ever One usage recharged at cost (from the signed `CostStatement`).
    pub ever_one_usage_minor: i64,
    /// Holdback withheld.
    pub holdback_withheld_minor: i64,
    /// Holdback released.
    pub holdback_released_minor: i64,
    /// Clawbacks.
    pub clawbacks_minor: i64,
    /// Receivables netted.
    pub receivables_netted_minor: i64,
    /// Paid out.
    pub payout_minor: i64,
    /// Payable at the period's end.
    pub closing_payable_minor: i64,
    /// Receivable at the period's end.
    pub closing_receivable_minor: i64,
    /// The statement's sections (per slot, trials, direct engagements in hours, disputes …).
    pub sections: Value,
    /// When it was paid.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub paid_at: Option<OffsetDateTime>,
    /// Created.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
}

const COLUMNS: &str = "id, period::text AS period, status, currency::text AS currency, opening_payable_minor, \
    gross_ever_now_minor, gross_everworks_minor, channel_fees_minor, trial_fees_minor, ever_one_usage_minor, \
    holdback_withheld_minor, holdback_released_minor, clawbacks_minor, receivables_netted_minor, payout_minor, \
    closing_payable_minor, closing_receivable_minor, sections, paid_at, created_at";

fn from_row(r: &PgRow) -> Result<PayoutStatement, sqlx::Error> {
    Ok(PayoutStatement {
        id: r.try_get("id")?,
        period: r.try_get("period")?,
        status: r.try_get("status")?,
        currency: r.try_get("currency")?,
        opening_payable_minor: r.try_get("opening_payable_minor")?,
        gross_ever_now_minor: r.try_get("gross_ever_now_minor")?,
        gross_everworks_minor: r.try_get("gross_everworks_minor")?,
        channel_fees_minor: r.try_get("channel_fees_minor")?,
        trial_fees_minor: r.try_get("trial_fees_minor")?,
        ever_one_usage_minor: r.try_get("ever_one_usage_minor")?,
        holdback_withheld_minor: r.try_get("holdback_withheld_minor")?,
        holdback_released_minor: r.try_get("holdback_released_minor")?,
        clawbacks_minor: r.try_get("clawbacks_minor")?,
        receivables_netted_minor: r.try_get("receivables_netted_minor")?,
        payout_minor: r.try_get("payout_minor")?,
        closing_payable_minor: r.try_get("closing_payable_minor")?,
        closing_receivable_minor: r.try_get("closing_receivable_minor")?,
        sections: r.try_get("sections")?,
        paid_at: r.try_get("paid_at")?,
        created_at: r.try_get("created_at")?,
    })
}

/// The provider's statements, newest first (tenant transaction: `provider_isolation` RLS).
pub async fn statements(
    conn: &mut PgConnection,
    provider: Uuid,
) -> Result<Vec<PayoutStatement>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM payout_statements WHERE provider_id = $1 AND provider_id = ANY (app_provider_ids()) \
         ORDER BY period DESC"
    )))
    .bind(provider)
    .fetch_all(conn)
    .await?;
    rows.iter().map(from_row).collect()
}

/// One statement of the provider.
pub async fn statement(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
) -> Result<Option<PayoutStatement>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM payout_statements WHERE id = $2 AND provider_id = $1 \
           AND provider_id = ANY (app_provider_ids())"
    )))
    .bind(provider)
    .bind(id)
    .fetch_optional(conn)
    .await?;
    row.as_ref().map(from_row).transpose()
}
