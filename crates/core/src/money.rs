// SPDX-License-Identifier: Apache-2.0
//! Money in integer minor units. `USD` for money, `MIN` (exponent 0) for minute pools.
//!
//! Ever Ops never prices anything (Now-vs-Ops boundary): money values only ever mirror what Ever Now
//! charged or settled, and minutes are never mixed with dollars in one amount.

use serde::{Deserialize, Serialize};

/// A currency (or the minute unit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Currency {
    /// US dollars, exponent 2.
    Usd,
    /// Minutes of an hour pool, exponent 0 (ledger only).
    Min,
}

impl Currency {
    /// The code stored in `char(3)` columns.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Usd => "USD",
            Self::Min => "MIN",
        }
    }

    /// Number of minor-unit digits.
    #[must_use]
    pub const fn exponent(self) -> u32 {
        match self {
            Self::Usd => 2,
            Self::Min => 0,
        }
    }
}

/// An amount in minor units of one currency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    /// Minor units (cents for USD, minutes for MIN).
    pub minor: i64,
    /// The unit.
    pub currency: Currency,
}

impl Money {
    /// Adds two amounts of the same unit; `None` on a unit mismatch or an overflow.
    #[must_use]
    pub fn checked_add(self, other: Self) -> Option<Self> {
        if self.currency != other.currency {
            return None;
        }
        self.minor.checked_add(other.minor).map(|minor| Self {
            minor,
            currency: self.currency,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minutes_never_mix_with_dollars() {
        let usd = Money {
            minor: 900,
            currency: Currency::Usd,
        };
        let min = Money {
            minor: 240,
            currency: Currency::Min,
        };
        assert_eq!(usd.checked_add(min), None);
        assert_eq!(
            min.checked_add(min),
            Some(Money {
                minor: 480,
                currency: Currency::Min
            })
        );
        assert_eq!(Currency::Min.code(), "MIN");
        assert_eq!(Currency::Min.exponent(), 0);
        assert_eq!(Currency::Usd.exponent(), 2);
    }
}
