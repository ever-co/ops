// SPDX-License-Identifier: Apache-2.0
//! The embedded migrations, the one pinned exception to sqlx's checksum check, and the functions that
//! run and verify them: [`crate::migrate`], [`crate::schema_status`] and [`crate::ensure_up_to_date`].
//!
//! sqlx records the SHA-384 of every applied migration in `_sqlx_migrations` and refuses to start when
//! the text of an applied migration has changed. The [`REWORDED`] migrations had only their `--`
//! comments reworded; their statements did not change. Each is pinned with two checksums, and only a
//! database that recorded exactly the earlier one, for a file whose text has exactly the current one,
//! is compared with the checksum it recorded. Any other difference is refused as before.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;

use sqlx::PgPool;
use sqlx::migrate::Migrator;

use crate::DbError;

/// The embedded migration set as it is in the source (`crates/db/migrations`; no plugin brings
/// migrations of its own). Run and verify it only through [`crate::migrate`] and
/// [`crate::schema_status`], which apply the [`REWORDED`] pins; tests use it to build a database at
/// an earlier head.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// An applied migration whose comments were reworded, with both checksums in hexadecimal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reworded {
    /// The migration's version.
    pub version: i64,
    /// The checksum a database recorded when it applied the earlier text.
    pub earlier: &'static str,
    /// The checksum of the text in the source.
    pub current: &'static str,
}

/// The reworded migrations. Both checksums are pinned, so any further edit is refused like every other.
pub const REWORDED: &[Reworded] = &[
    Reworded {
        version: 20_261_101_000_000,
        earlier: "26f6294a2a752fe31ca5a1c326be2c5cad99719d413d103e9ff24e5c207bae38d2a4bb0f939fe024e13eef14753c14b7",
        current: "75d3ffae7ff5c45f6f263688b55f38f65b07bbc412b45acc38dfd0b9334319edb378f4438db6a8564d368f984bc23626",
    },
    Reworded {
        version: 20_261_101_000_100,
        earlier: "cd7659ab6ae14621e6cce2c532de26631797eb57140a241c4c0d52bca4aba337b76ebe3153330b87c7597c4ad19c2bef",
        current: "82f58c702a16aaaf8ce13deeb6f9e3c73e5604cd500671ca9d93a432291133f6692ffc2e491f90ae212d76180f110ac3",
    },
    Reworded {
        version: 20_261_101_000_300,
        earlier: "235197981af7d14b59f3e23ef088357d3c7c81dc2a94c97c17923ba1a77bfde06c5305268c336af74daafc96a467d3c6",
        current: "2df20513edde82900405481a585c77c7262695db1f3106e93dffaa3a780da1f278c8daa735007d6c198bc4211e1b6848",
    },
    Reworded {
        version: 20_261_101_000_400,
        earlier: "3e295935e455f934420462cb8c4a4c6301c32fced780af8fc68e5433b294c5ffac2f17da465a2c25e78ec56da11f830d",
        current: "8fe97218b11c4f1bbdd676bb953ac62170ee443cc5bf6ddd34e4a9032f4c7a2234c58c885b6a13bede8af15d05013d3d",
    },
    Reworded {
        version: 20_261_101_000_500,
        earlier: "c02f669c792133af5d74e6e412e62480d3a4fe29513ec72c98e0354cfbc6f904871b3764208d05b917d270ec8ff521ad",
        current: "8edd207653b4e75c13243b1cf578a41188a8e9ffa9c4a17fdbcda25ba605531f9afc75c2b9ccd4651d5f93fc4f18fd14",
    },
    Reworded {
        version: 20_261_101_000_600,
        earlier: "09939d672269caeb2305abe5e082852681031a0f7817bfbf6c58f5703eb6ad465faa7a35584fa38118c8d017d04a4928",
        current: "f2f388da86e773dd5a3420196d6d53ffaffb2a36392464496930de808e888b3647ae6fa169bbe1e1816cb655607082d3",
    },
    Reworded {
        version: 20_261_101_000_700,
        earlier: "c059c09648eeb665c59d8de07c3aaa65a8a663ca3124cd52d7856969bb8c7bb1705a3ec681710df16af5c1f091982c15",
        current: "6aacbbe1dab7b36eadb2402c7c74e47e76e78a893f1db60be634736ec105d27e16a9b31012ea32aa73061d9fa644f068",
    },
    Reworded {
        version: 20_261_101_000_800,
        earlier: "4075e605aff4d04862c260b9819802335303dd8efb1ad8f46450344ab26842ab8e5a121737413340140c4780b52b045d",
        current: "a0836cb6f9c52dbe49ada178e68bb51ce4d94696a702d7dd307efd224e5d928125d6ddb70a1e965fddf5c9b4cd34eb06",
    },
    Reworded {
        version: 20_261_101_000_900,
        earlier: "66c35e0c30ba44a10d418516f52cdb11e21f7433912ac8368ab64e1955b5c21e8d8a6c237c33a5e5d9f71fef6b9f7001",
        current: "aa2b017e4015d1f27521510e546f2b79623257dee5358658cd522a71b2838dd811efbcfad50458aa6bd496ec1b5b6097",
    },
    Reworded {
        version: 20_261_101_001_000,
        earlier: "9dd55c1ee2bad21a3fabd2b28254adab87590fd23db8837e3f71265165c2f20289e56d26b6ad4527d8d5843d2b7331ac",
        current: "b327ab88a294e7556c2b7a414f5c06f921bf2f5983b7fc28463d551d35640ca307f133bc6af427dfbd3b5f81af098ba9",
    },
    Reworded {
        version: 20_261_101_001_100,
        earlier: "1eae544ad83d5307a56e4949159ad35b80f8e25a4603a53703ee4ac9688fa6a259b114f1706f91d8e7d9f146add6e2f9",
        current: "374d6de4aa47e08f7a1e3ebaf76502bcaf6caa72f8b5f598dd73aff954c168afa004653077b83472cb3c39841a6eac45",
    },
    Reworded {
        version: 20_261_101_001_200,
        earlier: "5397f1a66d9db39c8e093496125e211ed66d6a693f8e1bf7d99f47898065cee2e535f1c5463a98967ead220d5bfd792f",
        current: "ef11e45fac3683620169422d65f7123318a7cb6727e69b4f6e5baa2512b78280cf6651f06cc61ecb38e2a543233cb01f",
    },
    Reworded {
        version: 20_261_101_001_400,
        earlier: "9c6c5b81db2f76a041e543ea41963c0f9a03c9d7c385163c1dcb62d0bffb0acc75cfb80dc76f0990913df6b2b34603c0",
        current: "ec83017cf9b283715adbf0ff37810cfb76c6a694cce63760192e0fa7a75f38db99b6976e4e4e2e9764ebf5139fd6e86e",
    },
    Reworded {
        version: 20_261_101_001_500,
        earlier: "84ce9cc2948fdaef44d75e54f3d7cc42507ccf372b61648f0cc9164f3893439494f633896c04337503f048c59dcf1a67",
        current: "e7c1f17e8826c9d39d7bc8218bea8f80b08e4d5054f3003c85806b948bbac66fffff9c5c383de6605e9d384b7cc096e6",
    },
    Reworded {
        version: 20_261_101_001_600,
        earlier: "3cdc861c9a28cf7e90d0d10d11ae675312872e55ac305c8e9699f69bbd7cdfe2c831e8b0ed48166b8a2af83e471602cb",
        current: "3059b64c089cf3f21ee3a2060df3beffd95feebd407201fc561c4009a73b17d24a806ef56c65354e2048546b67595b92",
    },
    Reworded {
        version: 20_261_101_001_650,
        earlier: "e3fcbfe81bfad9be09f1e799e917fa622ea79b36a0d62a1e9fcac79c219fa203598c75414eded6395d1fb9cf18887f47",
        current: "494892eb7489ebd083b103bfdf9a210506ff6d1705cf4d4b78e4d47fabab2a012ca01f9b2c0704bc2590d21255bf9bd4",
    },
    Reworded {
        version: 20_261_101_001_700,
        earlier: "319046d7c54c22dcbd25e7fda4a2a8faa43443360660c02546aca10042e26c7bb16a83e500c950b7f07e9d189a47b384",
        current: "4315201fe1a557a896311cbb4894a0e3421ebe3190bfbf507006a32aedc7919405d49494622f85a69d6a13da227c7eb0",
    },
    Reworded {
        version: 20_261_101_001_800,
        earlier: "f9da5191e9af7871ae57586e97835b126d749e9400afde677b669cf0b06aec1c8cbbd24b1c6c06ddcea6c5260121444f",
        current: "2346449975eba924de44ca4f9969f7e74f6eb73f43f88b2a2734507d65d43f381acb4fcb99712d2a761a9834ff620319",
    },
    Reworded {
        version: 20_261_101_001_900,
        earlier: "32565023b50b9c002f6228ad898ecdff0b33fdadb2107ab598ea4b1034e53a21dc6101ce98556c7671ba9d7abafa39c6",
        current: "15814e4d9fea76c24e7bff995759ccc8d5318e2ef7610cc6da24f2c60e33824db8f81424a4fdf7b1b39264fd310dec7d",
    },
    Reworded {
        version: 20_261_101_002_000,
        earlier: "3612b37af31ebbddf0924bd840c56c9fdae8595160adbceb37f12547b2edb8518a9c31e4edcf14a32745438c885de523",
        current: "83fa29afce1f8d8454b66732ff1f987fc1a3052003610d3e5dcc32251bbeb9062f6db3ed4fa24291c5477a6e55bc43aa",
    },
    Reworded {
        version: 20_261_101_002_100,
        earlier: "e5b368d42c49760034dcc500c47b32e37f77d621b1949fe341939cfb6e0a902b7e50c2d5fc6731170fafea9b2cf9c613",
        current: "478fad439910471ff6e726bc7444eef7df8b3e06763af3a2ab843d0580c7d19b76de69af054ad11b3f82d4c2baf3ba22",
    },
    Reworded {
        version: 20_261_101_002_200,
        earlier: "f3b829b8455ca691c5aaf65dd4cdd594976bbd737e86f2623391c6d5f600882f8cd54891f0d96b96a57dcb2de9c9c461",
        current: "ae848e0c409c5934e96a1f01b2a09797185cf25397ba5a56f27cc11060985bb6642a05b72b62e10987e00625a4cbab8b",
    },
    Reworded {
        version: 20_261_101_002_300,
        earlier: "b905a965345a1fa2f75a6fe3b874f7fde1054a695aae002fc6d1220da372c7bc0dfb1f980174b30f6bbca1e3a4ea12bd",
        current: "90a15c276c9bcbea9608f0eab249dc71a5e1d4e6e362c3f16ed16fc77a62bf9f4d4f47acaffa6988d3b4c54f48e19ebd",
    },
    Reworded {
        version: 20_261_101_002_400,
        earlier: "78a27ddd614268c2771adf267ab684c61c9f754f22025de93bc0253919ce6ce4bd3a0afdea4986fd2fc8a4beece51f69",
        current: "d466d90034360a6c447f6ad9b169f3f0f6830b84d14652cd94f73588bedf6db9d83db7c3363c9cb3178bcbfa805d186d",
    },
    Reworded {
        version: 20_261_101_002_500,
        earlier: "9918225d79b0322f5bd039d91db6fb9cb07964e0089e22e9b9823bfac66eb4216a580fd32be1647cd74c3baeea4e8f6e",
        current: "7d25bdd1425765e49228c214091b5816d7e205492047b84e87a0ca5ab6cc286f91824ee1898dbf8c02e599023b60f02b",
    },
    Reworded {
        version: 20_261_101_002_600,
        earlier: "ac6a0aed6e3f277e47bb30e066bcc2a95d21fcb597f5cf788000ee189807ef21f851ccad4d78c40334e38e2dd1a29511",
        current: "ae7373b2d2c3cd633663058cea6970950ecca8c9cc47a1aeeac6b0582523600b61d0ffd63a55d0c80d8934f8d5aa6971",
    },
    Reworded {
        version: 20_261_101_002_700,
        earlier: "34ac5632bed34d02f26b7944f4b6b0a0cd597d40a6cd2366da00c4d1ec658eec53c95cad2f05493089124433425ac037",
        current: "21b81e7d6c214360660c12e77b7a926c395cfab4fb38f07f5d079f833f10bb33e42563fc4897840afba22b6c6e2bc5f8",
    },
    Reworded {
        version: 20_261_101_002_800,
        earlier: "69b738b2273ccfc4c2149759ef066ad470be6ae3ad643135807b85d61f5627856712b9508b42e2a9c8e72671ac2db6ee",
        current: "a06a24a78719ef35c137f17ed1597cd0fd84ffefbe619248a70d227aa4d757e8afb1ffd0d5fabda512732d9721008f52",
    },
    Reworded {
        version: 20_261_101_002_900,
        earlier: "2692845f0173e35418e7543a4c5c1a1df9aa6ba88d8881044e843b8a35e27d0d37e90baa28b38f54ebf312b314da49f7",
        current: "1d2e12d75eddb4a93e08f10f93ae44b9c8f15d9312e8481d1eea5145cc42be2f0bff88a38b8083c80df4c11e566c6b3a",
    },
    Reworded {
        version: 20_261_101_003_000,
        earlier: "2b23e1c1c7577938b0538e9d93f0a75b93e79302c856acc620f09a1cbe4520698f7432e1999cd07f46bcfb2460f0075a",
        current: "70bf5788a9fa5abb0f1d2e32f2e7006751bde2ce61c081be0ceb92b10cf93455b1ac1a9aef9c4bd111a37a3cd727d217",
    },
    Reworded {
        version: 20_261_101_003_100,
        earlier: "9a5618fd29cfb9825cd823e36b25758e001d832d15fd090f9eeefa09c68d57e3044eea6d43035aae643b5be65f97002b",
        current: "417df6cd9b83548b09df71a298937288131c30b2afb39b7da4c03bb0bb679e95ae6e24bc58dcd3af47f844839dd5d753",
    },
    Reworded {
        version: 20_261_101_003_200,
        earlier: "ed2e8134e710be610a2c94cb75abdafd14748708be8dc26c200dcc35d11e87c883414f594072198cfe15e777126bc447",
        current: "e34a6e7351d9ec9297234940453c01a43e329da2e7686642d50d1787df36ac7ad627a6733679943c6715853e2ea60d2b",
    },
    Reworded {
        version: 20_261_101_003_300,
        earlier: "ac3c3c4777069848c22ff791f3ee379bb803c7ecfb7cf0d5cdb68141f02e955cfdd96feec2dd54d0e539a6dede6f7e28",
        current: "35c49ac882d7ccf2abefd964de7526598553a26a6a2f36db9b7b3fce29fd033f7d5ef636ec025d7fa85d92ecd1ce370f",
    },
    Reworded {
        version: 20_261_101_003_400,
        earlier: "a5b8181dd6fee7098007f7959aa8c1f8e70af99f6e7cc852dde35977868ab0d3259f1b0171e2ef2d33933c150c745524",
        current: "cb7ea927b68aabd480d97c4dab14a11a20af1ec436c9d4f250f8714e04ef64eb9592c979125110b864150ad0729bb7c7",
    },
    Reworded {
        version: 20_261_101_003_500,
        earlier: "429eb56931a875aedc7652d1c556d482ca95e308c4e2dab7d940958d0d5ed7184105a6b78db217870c4eff2f462527dd",
        current: "ce4820282b6368a076afe5f5adf3295cb122ca0fd14fc18eb633ada90f11a0ad54af4c4ed57d3c1125628ed107ed65cd",
    },
];

/// Per recorded version: its checksum, and whether it applied successfully.
pub(crate) type Recorded = HashMap<i64, (Vec<u8>, bool)>;

/// The checksum the database recorded for each applied version; empty on a new database. Only reads:
/// nothing here writes to `_sqlx_migrations`, so an image with the earlier text still starts.
pub(crate) async fn recorded(pool: &PgPool) -> Result<Recorded, DbError> {
    let exists: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
        .fetch_one(pool)
        .await?;
    if !exists {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, Vec<u8>, bool)> =
        sqlx::query_as("SELECT version, checksum, success FROM _sqlx_migrations")
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(version, checksum, success)| (version, (checksum, success)))
        .collect())
}

/// `embedded`, with the checksum this database recorded on the migrations that were only reworded.
pub(crate) fn for_database(embedded: &Migrator, recorded: &Recorded) -> Migrator {
    let migrations = embedded
        .iter()
        .cloned()
        .map(|mut m| {
            if let Some((db, _)) = recorded.get(&m.version)
                && only_reworded(m.version, db, &m.checksum)
            {
                m.checksum = Cow::Owned(db.clone());
            }
            m
        })
        .collect();
    Migrator::with_migrations(migrations)
}

/// Whether `recorded` and `source` are exactly the two checksums pinned for `version`.
fn only_reworded(version: i64, recorded: &[u8], source: &[u8]) -> bool {
    REWORDED
        .iter()
        .any(|r| r.version == version && hex(recorded) == r.earlier && hex(source) == r.current)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use super::{HashMap, MIGRATOR, Migrator, REWORDED, for_database, hex};

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .filter_map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
            .collect()
    }

    fn checksum(m: &Migrator, version: i64) -> String {
        m.iter()
            .find(|x| x.version == version)
            .map(|x| hex(&x.checksum))
            .unwrap_or_default()
    }

    #[test]
    fn every_pin_names_the_text_in_the_source() {
        let mut versions: Vec<i64> = REWORDED.iter().map(|r| r.version).collect();
        versions.sort_unstable();
        versions.dedup();
        assert_eq!(versions.len(), REWORDED.len(), "a migration is pinned once");
        for r in REWORDED {
            assert_eq!(checksum(&MIGRATOR, r.version), r.current, "{}", r.version);
            assert_ne!(r.earlier, r.current);
            assert_eq!(unhex(r.earlier).len(), 48, "{}", r.version);
        }
    }

    #[test]
    fn only_the_pinned_pair_takes_the_recorded_checksum() {
        for r in REWORDED {
            let holds = |sum: &str| HashMap::from([(r.version, (unhex(sum), true))]);
            let earlier = for_database(&MIGRATOR, &holds(r.earlier));
            assert_eq!(checksum(&earlier, r.version), r.earlier);

            // the current text, a checksum nobody pinned, and a new database
            for other in [holds(r.current), holds(&"00".repeat(48)), HashMap::new()] {
                assert_eq!(
                    checksum(&for_database(&MIGRATOR, &other), r.version),
                    r.current
                );
            }

            // the same database, and a source text edited once more
            let edited = Migrator::with_migrations(
                MIGRATOR
                    .iter()
                    .cloned()
                    .map(|mut m| {
                        m.checksum = vec![7; 48].into();
                        m
                    })
                    .collect(),
            );
            assert_eq!(
                checksum(&for_database(&edited, &holds(r.earlier)), r.version),
                "07".repeat(48)
            );
        }
    }

    #[test]
    fn a_pin_never_applies_to_another_version() {
        let Some(r) = REWORDED.first() else { return };
        let other = MIGRATOR
            .iter()
            .map(|m| m.version)
            .find(|v| REWORDED.iter().all(|p| p.version != *v));
        if let Some(v) = other {
            let held = HashMap::from([(v, (unhex(r.earlier), true))]);
            assert_ne!(checksum(&for_database(&MIGRATOR, &held), v), r.earlier);
        }
    }
}
