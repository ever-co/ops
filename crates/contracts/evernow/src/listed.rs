// SPDX-License-Identifier: Apache-2.0
//! A listing **as Ever Now really holds it** — the price read-back Ever Ops mirrors (every price Ever Ops shows
//! is read from Ever Now; nothing here is ever written back).
//!
//! Two sources carry the same facts in slightly different clothes, and [`ListedFacts`] reads both:
//!
//! - `GET /v1/seller-workspace/accounts/{id}/listing` — `{mode, list_price_minor, floor_minor, block_minutes,
//!   currency, offers: [{offer: "block" | "hours:N", hours, discount_bps, price_minor, available, …}],
//!   billing_mode, paused, version}`;
//! - the `listing.updated` event — `{version, listing: {mode, list_price_minor, floor_minor, block_nanos,
//!   currency, offers: [{hours, discount_bps}], billing_mode, paused}}` (its JSON Schema and fixtures are copied
//!   under `fixtures/events/`).
//!
//! What the fields mean on Ever Now: a `fixed_price` listing has an **hourly list price**
//! (`list_price_minor`) and optional prepaid **hour blocks** with a discount each; an `auction` listing has a
//! floor per block of `block_minutes` and no list price. `version` is a digest (text), not a counter.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A prepaid hour block: so many hours at a discount on the list price.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HourBlock {
    /// Hours in the block.
    pub hours: u32,
    /// The discount in basis points.
    pub discount_bps: u32,
}

/// What Ever Ops mirrors of a listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedFacts {
    /// Ever Now's listing version: a digest that changes when the listing does.
    pub version: String,
    /// ISO 4217.
    pub currency: String,
    /// `fixed_price` | `auction`.
    pub mode: String,
    /// The hourly list price of a fixed-price listing, in minor units.
    pub list_price_minor: Option<i64>,
    /// The floor of an auction listing, per block of [`Self::block_minutes`].
    pub floor_minor: Option<i64>,
    /// The size of one block in minutes.
    pub block_minutes: Option<i64>,
    /// The prepaid hour blocks of a fixed-price listing.
    pub hour_blocks: Vec<HourBlock>,
    /// Teams: `team_rate` | `per_member`, when stated.
    pub billing_mode: Option<String>,
    /// Paused: no new sales.
    pub paused: bool,
}

fn blocks(offers: &Value) -> Vec<HourBlock> {
    offers
        .as_array()
        .map(|list| {
            list.iter()
                // the API also lists the base block itself (`offer: "block"`): that is the listing, not an offer
                .filter(|o| o["offer"].as_str() != Some("block"))
                .filter_map(|o| {
                    Some(HourBlock {
                        hours: u32::try_from(o["hours"].as_u64()?).ok()?,
                        discount_bps: u32::try_from(o["discount_bps"].as_u64().unwrap_or(0)).ok()?,
                    })
                })
                .filter(|b| b.hours > 0 && b.discount_bps <= 10_000)
                .collect()
        })
        .unwrap_or_default()
}

fn facts(version: &Value, listing: &Value, block_minutes: Option<i64>) -> Option<ListedFacts> {
    let currency = listing["currency"].as_str().filter(|c| c.len() == 3)?;
    let mode = match listing["mode"].as_str() {
        Some("fixed_price") => "fixed_price",
        // a listing written before modes existed is an auction
        Some("auction") | None => "auction",
        Some(_) => return None,
    };
    Some(ListedFacts {
        version: version
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 128)?
            .to_owned(),
        currency: currency.to_owned(),
        mode: mode.to_owned(),
        list_price_minor: listing["list_price_minor"].as_i64().filter(|p| *p > 0),
        floor_minor: listing["floor_minor"].as_i64().filter(|p| *p > 0),
        block_minutes: block_minutes.filter(|m| *m > 0),
        hour_blocks: blocks(&listing["offers"]),
        billing_mode: listing["billing_mode"]
            .as_str()
            .filter(|m| *m == "team_rate" || *m == "per_member")
            .map(ToOwned::to_owned),
        paused: listing["paused"].as_bool().unwrap_or(false),
    })
}

impl ListedFacts {
    /// Reads `GET /v1/seller-workspace/accounts/{id}/listing` (`None` when the body is not that shape).
    #[must_use]
    pub fn from_api(body: &Value) -> Option<Self> {
        facts(&body["version"], body, body["block_minutes"].as_i64())
    }

    /// Reads the `data` of a `listing.updated` event (`None` when it is not that shape).
    #[must_use]
    pub fn from_event(data: &Value) -> Option<Self> {
        let minutes = data["listing"]["block_nanos"]
            .as_str()
            .and_then(|n| n.parse::<i64>().ok())
            .map(|n| n / 60_000_000_000);
        facts(&data["version"], &data["listing"], minutes)
    }

    /// The same facts from the integrations-spec listing (what `ever-now-fake` answers): a price there
    /// is an hourly list price, a team's rate its team rate.
    #[must_use]
    pub fn from_spec_listing(l: &crate::Listing) -> Self {
        let price = l.team_rate_minor.or(l.price_minor).filter(|p| *p > 0);
        Self {
            version: l.version.to_string(),
            currency: l.currency.clone(),
            mode: if price.is_some() {
                "fixed_price"
            } else {
                "auction"
            }
            .to_owned(),
            list_price_minor: price,
            floor_minor: None,
            block_minutes: Some(60),
            hour_blocks: l
                .block_discounts
                .iter()
                .map(|b| HourBlock {
                    hours: b.hours,
                    discount_bps: b.discount_bps,
                })
                .collect(),
            billing_mode: l
                .billing_mode
                .clone()
                .filter(|m| m == "team_rate" || m == "per_member"),
            paused: l.paused,
        }
    }

    /// The hourly price a buyer is quoted, when the listing has one (a fixed-price listing's list price).
    #[must_use]
    pub fn hourly_minor(&self) -> Option<i64> {
        self.list_price_minor.filter(|_| self.mode == "fixed_price")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{HourBlock, ListedFacts};

    fn fixture(name: &str) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/events")
            .join(name);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(!text.is_empty(), "fixture {} is missing", path.display());
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    #[test]
    fn ever_nows_listing_updated_fixtures_are_read() {
        let schema = fixture("listing.updated.v1.schema.json");
        let validator = match jsonschema::validator_for(&schema) {
            Ok(v) => v,
            Err(e) => panic!("the copied listing.updated schema does not compile: {e}"),
        };
        let fixed = fixture("listing.updated.v1.valid-fixed-price.json");
        assert!(validator.is_valid(&fixed));
        let f = ListedFacts::from_event(&fixed);
        assert_eq!(
            f,
            Some(ListedFacts {
                version: "4f1c0a9be27d3c55".to_owned(),
                currency: "USD".to_owned(),
                mode: "fixed_price".to_owned(),
                list_price_minor: Some(2900),
                floor_minor: Some(8000),
                block_minutes: Some(60),
                hour_blocks: vec![
                    HourBlock {
                        hours: 10,
                        discount_bps: 1000
                    },
                    HourBlock {
                        hours: 40,
                        discount_bps: 1500
                    },
                ],
                billing_mode: None,
                paused: false,
            })
        );
        assert_eq!(f.and_then(|f| f.hourly_minor()), Some(2900));
        // an auction listing has a floor and no hourly price
        let auction = fixture("listing.updated.v1.valid.json");
        assert!(validator.is_valid(&auction));
        let a = ListedFacts::from_event(&auction);
        assert_eq!(a.as_ref().map(|a| a.mode.as_str()), Some("auction"));
        assert_eq!(a.and_then(|a| a.hourly_minor()), None);
    }

    #[test]
    fn the_api_read_is_the_same_facts() {
        let body = json!({
            "block_minutes": 60, "floor_minor": 8900, "currency": "USD", "pending_floor_minor": null,
            "lead_minutes": 0, "escrow": false, "paused": true, "start_rule": "queue", "mode": "fixed_price",
            "list_price_minor": 8900,
            "offers": [
                { "offer": "block", "hours": 1, "block_minutes": 60, "discount_bps": 0, "price_minor": 8900,
                  "currency": "USD", "available": true, "reason": null },
                { "offer": "hours:20", "hours": 20, "block_minutes": 1200, "discount_bps": 500, "price_minor": 169_100,
                  "currency": "USD", "available": true, "reason": null }
            ],
            "billing_mode": "team_rate", "version": "9d2e", "source": "console"
        });
        let f = ListedFacts::from_api(&body);
        assert_eq!(
            f.as_ref().map(|f| (
                f.hourly_minor(),
                f.paused,
                f.billing_mode.as_deref(),
                f.version.as_str()
            )),
            Some((Some(8900), true, Some("team_rate"), "9d2e"))
        );
        assert_eq!(
            f.map(|f| f.hour_blocks),
            Some(vec![HourBlock {
                hours: 20,
                discount_bps: 500
            }]),
            "the base block is the listing, not an offer"
        );
        // not a listing: no version, a mode Ever Ops does not know
        assert!(ListedFacts::from_api(&json!({ "currency": "USD" })).is_none());
        assert!(
            ListedFacts::from_api(&json!({ "currency": "USD", "version": "v", "mode": "lottery" }))
                .is_none()
        );
    }
}
