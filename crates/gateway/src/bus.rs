// SPDX-License-Identifier: Apache-2.0
//! Valkey streams (connector-gateway-spec §7.1, §10.4, §10.8): the ingress appends each stored event's id to
//! `gw:norm:{shard}` (`shard = xxhash64(conversation key) % shards` keeps a conversation in order), the router reads
//! its shards with a consumer group, routes and `XACK`s; entries idle for 60 s are reclaimed (`XAUTOCLAIM`).
//!
//! **Postgres is the truth, Valkey the transport** (A4): an event is routed exactly once because routing locks its
//! `gw_events` row (`routed_at IS NULL … FOR UPDATE SKIP LOCKED`); a stream entry is only a prompt to look. When Valkey
//! is absent (self-host without the `valkey` profile) or down, the router polls Postgres every 2 s for unrouted events
//! and `ever_ops_gw_degraded_mode{component="valkey"}` reads 1 — nothing is lost, the 200 to the tool is never withheld.
//!
//! Connection: `EVER_OPS_VALKEY_URL` (one node: self-host) or `EVER_OPS_VALKEY_SENTINELS` + `EVER_OPS_VALKEY_MASTER`
//! (hosted: the master is asked of the sentinels on every (re)connect — never through a VIP that can pin to a replica);
//! `EVER_OPS_VALKEY_PASSWORD`; keys prefixed `EVER_OPS_VALKEY_PREFIX` (`ever-ops:<env>:`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ever_ops_core::env::{ConfigError, Env, Source};
use redis::aio::MultiplexedConnection;
use tokio::sync::Mutex;

/// Shards of the normalised stream.
pub const NORM_SHARDS: u64 = 16;
/// The router's consumer group.
pub const ROUTER_GROUP: &str = "router";
/// Entries kept per stream (`MAXLEN ~`).
pub const STREAM_MAXLEN: u64 = 100_000;
/// An entry idle this long is reclaimed by another consumer.
pub const RECLAIM_IDLE_MS: u64 = 60_000;

/// Where Valkey is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// One node (`redis://host:6379`).
    Url(String),
    /// Sentinels and the master's name.
    Sentinel {
        /// `host:port` of each sentinel.
        sentinels: Vec<String>,
        /// The master's name.
        master: String,
    },
}

/// The bus configuration.
#[derive(Clone, PartialEq, Eq)]
pub struct BusConfig {
    /// Where.
    pub target: Target,
    /// The password.
    pub password: Option<String>,
    /// The key prefix.
    pub prefix: String,
}

impl std::fmt::Debug for BusConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BusConfig")
            .field("target", &self.target)
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

impl BusConfig {
    /// From the environment; `None` when no Valkey is configured.
    ///
    /// # Errors
    /// A malformed URL, sentinels without a master.
    pub fn from_env<S: Source>(env: &Env<S>) -> Result<Option<Self>, ConfigError> {
        let password = env.optional("EVER_OPS_VALKEY_PASSWORD")?;
        let prefix = env
            .optional("EVER_OPS_VALKEY_PREFIX")?
            .unwrap_or_else(|| "ever-ops:".to_owned());
        if let Some(url) = env.optional("EVER_OPS_VALKEY_URL")? {
            if !(url.starts_with("redis://") || url.starts_with("rediss://")) {
                return Err(ConfigError::Malformed {
                    name: "EVER_OPS_VALKEY_URL".to_owned(),
                    reason: "redis:// or rediss://".to_owned(),
                });
            }
            return Ok(Some(Self {
                target: Target::Url(url),
                password,
                prefix,
            }));
        }
        let Some(sentinels) = env.optional("EVER_OPS_VALKEY_SENTINELS")? else {
            return Ok(None);
        };
        let master = env
            .optional("EVER_OPS_VALKEY_MASTER")?
            .ok_or_else(|| ConfigError::Missing("EVER_OPS_VALKEY_MASTER".to_owned()))?;
        Ok(Some(Self {
            target: Target::Sentinel {
                sentinels: sentinels
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect(),
                master,
            },
            password,
            prefix,
        }))
    }
}

/// Valkey failures (the caller falls back to Postgres).
#[derive(Debug, Clone, thiserror::Error)]
#[error("valkey: {0}")]
pub struct BusError(String);

impl From<redis::RedisError> for BusError {
    fn from(e: redis::RedisError) -> Self {
        Self(e.to_string())
    }
}

/// One stream entry: its id and the event id it carries.
pub type Entry = (String, String);

/// The stream client (one per process; reconnects on failure).
pub struct Bus {
    cfg: BusConfig,
    conn: Mutex<Option<MultiplexedConnection>>,
    degraded: AtomicBool,
}

impl std::fmt::Debug for Bus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bus")
            .field("cfg", &self.cfg)
            .field("degraded", &self.degraded())
            .finish_non_exhaustive()
    }
}

/// The shard of a conversation key (xxhash64, so every process agrees).
#[must_use]
pub fn shard_of(conversation_key: &str) -> u64 {
    twox_hash::XxHash64::oneshot(0, conversation_key.as_bytes()) % NORM_SHARDS
}

impl Bus {
    /// A bus for `cfg` (connects lazily).
    #[must_use]
    pub fn new(cfg: BusConfig) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            conn: Mutex::new(None),
            degraded: AtomicBool::new(false),
        })
    }

    /// Whether the last call failed (`ever_ops_gw_degraded_mode{component="valkey"}`).
    #[must_use]
    pub fn degraded(&self) -> bool {
        self.degraded.load(Ordering::Relaxed)
    }

    /// The full key of a stream.
    #[must_use]
    pub fn key(&self, stream: &str) -> String {
        format!("{}{stream}", self.cfg.prefix)
    }

    async fn master_url(&self) -> Result<String, BusError> {
        match &self.cfg.target {
            Target::Url(u) => Ok(u.clone()),
            Target::Sentinel { sentinels, master } => {
                let mut last = String::from("no sentinel answered");
                for s in sentinels {
                    let client = redis::Client::open(format!("redis://{s}"))?;
                    let attempt = tokio::time::timeout(Duration::from_secs(2), async {
                        let mut c = client.get_multiplexed_async_connection().await?;
                        let addr: Vec<String> = redis::cmd("SENTINEL")
                            .arg("get-master-addr-by-name")
                            .arg(master)
                            .query_async(&mut c)
                            .await?;
                        Ok::<_, redis::RedisError>(addr)
                    })
                    .await;
                    match attempt {
                        Ok(Ok(addr)) if addr.len() == 2 => {
                            return Ok(format!("redis://{}:{}", addr[0], addr[1]));
                        }
                        Ok(Ok(_)) => last = format!("{s}: master `{master}` unknown"),
                        Ok(Err(e)) => last = format!("{s}: {e}"),
                        Err(_) => last = format!("{s}: timed out"),
                    }
                }
                Err(BusError(last))
            }
        }
    }

    async fn connection(&self) -> Result<MultiplexedConnection, BusError> {
        let mut guard = self.conn.lock().await;
        if let Some(c) = guard.as_ref() {
            return Ok(c.clone());
        }
        let url = self.master_url().await?;
        let mut info: redis::ConnectionInfo = url.as_str().parse()?;
        if let Some(p) = &self.cfg.password {
            info.redis.password = Some(p.clone());
        }
        let client = redis::Client::open(info)?;
        let c = tokio::time::timeout(
            Duration::from_secs(3),
            client.get_multiplexed_async_connection(),
        )
        .await
        .map_err(|_| BusError("connect timed out".to_owned()))??;
        *guard = Some(c.clone());
        Ok(c)
    }

    async fn run<T: redis::FromRedisValue>(&self, cmd: &redis::Cmd) -> Result<T, BusError> {
        let mut c = self.connection().await?;
        let answer = tokio::time::timeout(Duration::from_secs(5), cmd.query_async(&mut c)).await;
        match answer {
            Ok(Ok(v)) => {
                self.degraded.store(false, Ordering::Relaxed);
                Ok(v)
            }
            Ok(Err(e)) => {
                self.fail().await;
                Err(e.into())
            }
            Err(_) => {
                self.fail().await;
                Err(BusError("timed out".to_owned()))
            }
        }
    }

    async fn fail(&self) {
        self.degraded.store(true, Ordering::Relaxed);
        *self.conn.lock().await = None;
    }

    /// Appends `id` to `stream` (`XADD … MAXLEN ~ …`).
    ///
    /// # Errors
    /// Valkey unreachable (the caller relies on the Postgres poll).
    pub async fn publish(&self, stream: &str, id: &str) -> Result<(), BusError> {
        let mut cmd = redis::cmd("XADD");
        cmd.arg(self.key(stream))
            .arg("MAXLEN")
            .arg("~")
            .arg(STREAM_MAXLEN)
            .arg("*")
            .arg("id")
            .arg(id);
        let _: String = self.run(&cmd).await?;
        Ok(())
    }

    /// Creates the consumer group of `stream` (idempotent).
    async fn ensure_group(&self, stream: &str, group: &str) -> Result<(), BusError> {
        let mut cmd = redis::cmd("XGROUP");
        cmd.arg("CREATE")
            .arg(self.key(stream))
            .arg(group)
            .arg("0")
            .arg("MKSTREAM");
        match self.run::<String>(&cmd).await {
            Ok(_) => Ok(()),
            Err(BusError(e)) if e.contains("BUSYGROUP") => {
                self.degraded.store(false, Ordering::Relaxed);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Reads new entries of `stream` for `consumer` (`XREADGROUP … >`), waiting up to `block`.
    ///
    /// # Errors
    /// Valkey unreachable.
    pub async fn read(
        &self,
        stream: &str,
        group: &str,
        consumer: &str,
        count: usize,
        block: Duration,
    ) -> Result<Vec<Entry>, BusError> {
        self.ensure_group(stream, group).await?;
        let mut cmd = redis::cmd("XREADGROUP");
        cmd.arg("GROUP")
            .arg(group)
            .arg(consumer)
            .arg("COUNT")
            .arg(count)
            .arg("BLOCK")
            .arg(u64::try_from(block.as_millis()).unwrap_or(u64::MAX))
            .arg("STREAMS")
            .arg(self.key(stream))
            .arg(">");
        let reply: redis::Value = self.run(&cmd).await?;
        Ok(entries(&reply))
    }

    /// Takes over entries idle for [`RECLAIM_IDLE_MS`] (a consumer that died mid-batch).
    ///
    /// # Errors
    /// Valkey unreachable.
    pub async fn reclaim(
        &self,
        stream: &str,
        group: &str,
        consumer: &str,
    ) -> Result<Vec<Entry>, BusError> {
        self.ensure_group(stream, group).await?;
        let mut cmd = redis::cmd("XAUTOCLAIM");
        cmd.arg(self.key(stream))
            .arg(group)
            .arg(consumer)
            .arg(RECLAIM_IDLE_MS)
            .arg("0-0")
            .arg("COUNT")
            .arg(100);
        let reply: redis::Value = self.run(&cmd).await?;
        // [next-cursor, [[id, [field, value…]] …], deleted…]
        match reply {
            redis::Value::Array(parts) if parts.len() >= 2 => Ok(entries_of_list(&parts[1])),
            _ => Ok(Vec::new()),
        }
    }

    /// Acknowledges entries.
    ///
    /// # Errors
    /// Valkey unreachable (the entries are reclaimed and routed again — a no-op, routing is idempotent).
    pub async fn ack(&self, stream: &str, group: &str, ids: &[String]) -> Result<(), BusError> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut cmd = redis::cmd("XACK");
        cmd.arg(self.key(stream)).arg(group);
        for id in ids {
            cmd.arg(id);
        }
        let _: i64 = self.run(&cmd).await?;
        Ok(())
    }
}

fn text_of(v: &redis::Value) -> Option<String> {
    match v {
        redis::Value::BulkString(b) => String::from_utf8(b.clone()).ok(),
        redis::Value::SimpleString(s) => Some(s.clone()),
        _ => None,
    }
}

fn entries_of_list(list: &redis::Value) -> Vec<Entry> {
    let redis::Value::Array(items) = list else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let redis::Value::Array(pair) = item else {
            continue;
        };
        let (Some(id), Some(redis::Value::Array(fields))) =
            (pair.first().and_then(text_of), pair.get(1))
        else {
            continue;
        };
        let mut it = fields.iter();
        while let (Some(k), Some(v)) = (it.next(), it.next()) {
            if text_of(k).as_deref() == Some("id")
                && let Some(event) = text_of(v)
            {
                out.push((id.clone(), event));
            }
        }
    }
    out
}

/// `XREADGROUP`'s reply: `[[stream, [[id, [field, value…]] …]] …]` (RESP2) or a map (RESP3).
fn entries(reply: &redis::Value) -> Vec<Entry> {
    match reply {
        redis::Value::Array(streams) => streams
            .iter()
            .flat_map(|s| match s {
                redis::Value::Array(pair) if pair.len() == 2 => entries_of_list(&pair[1]),
                _ => Vec::new(),
            })
            .collect(),
        redis::Value::Map(m) => m.iter().flat_map(|(_, v)| entries_of_list(v)).collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shards_are_stable_and_bounded() {
        let a = shard_of("linear:org:team:issue");
        assert_eq!(a, shard_of("linear:org:team:issue"));
        assert!(a < NORM_SHARDS);
    }

    #[test]
    fn replies_parse() {
        let bulk = |s: &str| redis::Value::BulkString(s.as_bytes().to_vec());
        let reply = redis::Value::Array(vec![redis::Value::Array(vec![
            bulk("ever-ops:gw:norm:3"),
            redis::Value::Array(vec![redis::Value::Array(vec![
                bulk("1-0"),
                redis::Value::Array(vec![bulk("id"), bulk("event-1")]),
            ])]),
        ])]);
        assert_eq!(entries(&reply), [("1-0".to_owned(), "event-1".to_owned())]);
        assert!(entries(&redis::Value::Nil).is_empty());
    }

    #[test]
    fn config_from_env() {
        use std::collections::HashMap;
        let env = |pairs: &[(&str, &str)]| {
            Env::from_source(
                pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect::<HashMap<_, _>>(),
            )
        };
        assert_eq!(BusConfig::from_env(&env(&[])), Ok(None));
        let url = BusConfig::from_env(&env(&[("EVER_OPS_VALKEY_URL", "redis://valkey:6379")]));
        assert!(matches!(
            url,
            Ok(Some(BusConfig {
                target: Target::Url(_),
                ..
            }))
        ));
        assert!(BusConfig::from_env(&env(&[("EVER_OPS_VALKEY_URL", "http://x")])).is_err());
        assert!(BusConfig::from_env(&env(&[("EVER_OPS_VALKEY_SENTINELS", "a:26379")])).is_err());
        let s = BusConfig::from_env(&env(&[
            ("EVER_OPS_VALKEY_SENTINELS", "a:26379, b:26379"),
            ("EVER_OPS_VALKEY_MASTER", "valkey"),
        ]));
        assert!(
            matches!(s, Ok(Some(BusConfig { target: Target::Sentinel { ref sentinels, .. }, .. })) if sentinels.len() == 2)
        );
    }
}
