// SPDX-License-Identifier: Apache-2.0
//! Seed sets (data-model §9; testing-strategy §3.5, §9): SQL files embedded at compile time
//! (`crates/db/seeds/*.sql`), applied in ONE transaction on the system pool (`ever_ops_worker`).
//!
//! Every set is **deterministic** (ids are md5-derived from natural keys, timestamps fixed to the seed epoch,
//! ledger entries carry fixed ULIDs) and **idempotent** (every insert `ON CONFLICT DO NOTHING`, every update
//! guarded so a re-run touches no row). The session runs in UTC so date arithmetic is the same everywhere.
//!
//! | Set | Files | Notes |
//! |---|---|---|
//! | `platform` | `00_platform` | reference data only; part of every set |
//! | `sample-agency` | + `10_sample_agency` | a made-up agency for local and demo use; needs the owner's sign-in e-mail |
//! | `demo` | + `10_sample_agency` + `20_demo` | dev / local only |
//! | `scale` | + `30_scale` | the load-test corpus; `scale_factor` 1.0 = the full testing-strategy §3.5 size |

use sqlx::PgPool;

use crate::DbError;

const PLATFORM: &str = include_str!("../seeds/00_platform.sql");
const SAMPLE_AGENCY: &str = include_str!("../seeds/10_sample_agency.sql");
const DEMO: &str = include_str!("../seeds/20_demo.sql");
const SCALE: &str = include_str!("../seeds/30_scale.sql");

/// The owner e-mail the `demo` set uses for Sample Agency when none is given (synthetic, dev only).
pub const DEMO_SAMPLE_AGENCY_OWNER: &str = "rhea@sample-agency.example.test";

/// Which seed set to apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedSet {
    /// Reference data only (categories, blocked trial domains, tax rules, tiers, SLAs, flags, settings, legal).
    Platform,
    /// `platform` + Sample Agency, a made-up agency for local and demo use (data-model §9 items 0–11).
    SampleAgency,
    /// `sample-agency` + the dev demo scenario (data-model §9 item 12).
    Demo,
    /// `platform` + the load-test corpus (testing-strategy §3.5).
    Scale,
}

impl SeedSet {
    /// The SQL files of the set, in order.
    #[must_use]
    pub fn files(self) -> &'static [&'static str] {
        match self {
            Self::Platform => &[PLATFORM],
            Self::SampleAgency => &[PLATFORM, SAMPLE_AGENCY],
            Self::Demo => &[PLATFORM, SAMPLE_AGENCY, DEMO],
            Self::Scale => &[PLATFORM, SCALE],
        }
    }
}

/// Parameters of a seed run.
#[derive(Debug, Clone)]
pub struct SeedOptions {
    /// The sign-in e-mail of Sample Agency's owner (`sample-agency`, `demo`).
    pub owner_email: Option<String>,
    /// The `scale` corpus size (1.0 = 500 providers, 2k teams, 10k orgs, 50k instances, 10M meter events).
    pub scale_factor: f64,
}

impl Default for SeedOptions {
    fn default() -> Self {
        Self {
            owner_email: None,
            scale_factor: 1.0,
        }
    }
}

/// Applies a seed set in one transaction on `pool` (the system pool: `ever_ops_worker`).
pub async fn apply(pool: &PgPool, set: SeedSet, options: &SeedOptions) -> Result<(), DbError> {
    let owner = match (set, options.owner_email.as_deref()) {
        (SeedSet::Demo, None) => DEMO_SAMPLE_AGENCY_OWNER.to_owned(),
        (_, Some(email)) => email.to_owned(),
        (_, None) => String::new(),
    };
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL timezone = 'UTC'")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "SELECT set_config('ever_ops_seed.owner_email', $1, true), \
                set_config('ever_ops_seed.scale_factor', $2, true)",
    )
    .bind(owner)
    .bind(options.scale_factor.to_string())
    .execute(&mut *tx)
    .await?;
    for sql in set.files() {
        sqlx::raw_sql(*sql).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
