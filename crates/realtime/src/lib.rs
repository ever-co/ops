// SPDX-License-Identifier: Apache-2.0
//! Realtime (api-spec §10): the frames of `GET /rt/sse`, read from the transactional outbox (`ops_outbox`) on the
//! system pool — the topics a connection may read are decided by the API before anything is read here.
//!
//! Every outbox row carries its topic's sequence number, taken under a lock on the topic's counter that the writing
//! transaction holds until it commits, so within a topic the sequence is gap-free in commit order. Each connection
//! follows every topic by sequence, and a frame's `id` is a **cursor** of all its topics' positions, so a client that
//! reconnects with `Last-Event-ID` is replayed exactly what it missed on every topic (at most [`REPLAY_WINDOW_SECS`]
//! old and [`REPLAY_MAX_PER_TOPIC`] per topic, else `event: reset`).
//!
//! One [`Hub`] per process polls the outbox once a second for the topics anyone follows and fans the frames out to
//! the connections (a bounded queue each; a connection that cannot keep up is dropped and reconnects). The hub caps
//! the streams of one user and of the process.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use tokio::sync::mpsc;
use uuid::Uuid;

/// A heartbeat comment every 25 seconds keeps proxies from closing an idle stream.
pub const HEARTBEAT_SECS: u64 = 25;
/// How often the hub looks for new events.
pub const POLL_MILLIS: u64 = 1_000;
/// How often a connection's session and topics are authorised again (revocation ends a topic with `event: denied`).
pub const REAUTHORIZE_SECS: u64 = 30;
/// How old the oldest replayed event may be.
pub const REPLAY_WINDOW_SECS: i64 = 300;
/// The most events one topic replays; more is a `reset`.
pub const REPLAY_MAX_PER_TOPIC: i64 = 500;
/// The most events one replay sends in all; more is a `reset`.
pub const REPLAY_MAX: usize = 1_000;
/// The most topics one connection follows.
pub const MAX_TOPICS: usize = 20;
/// The most streams one user has open at once.
pub const MAX_STREAMS_PER_USER: usize = 5;
/// The most streams one process serves.
pub const MAX_STREAMS: usize = 1_000;
/// The most events one hub poll reads.
pub const POLL_BATCH: i64 = 1_000;
/// Frames queued for one connection before it counts as too slow (dropped; the client reconnects).
pub const QUEUE: usize = 512;

/// Why a topic list is refused before the stream starts.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TopicError {
    /// No topic.
    #[error("name at least one topic")]
    Empty,
    /// More than [`MAX_TOPICS`].
    #[error("at most 20 topics per connection")]
    TooMany,
    /// Not a topic of the grammar.
    #[error("`{0}` is not a topic")]
    Malformed(String),
}

/// A parsed topic: its kind, the id it is about and the rest (`org:<uuid>:instances` → `("org", <uuid>,
/// ["instances"])`); `name` is canonical (lower-case hyphenated ids), the name the writers use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    /// The canonical name.
    pub name: String,
    /// `org` | `engagement` | `instance` | `provider` | `user` | `staff`.
    pub kind: String,
    /// The subject's id (absent for `staff:*`).
    pub id: Option<Uuid>,
    /// The rest (`instances`, `queue:all`, …; for `staff:*` the stream's name).
    pub rest: Vec<String>,
}

/// Parses `?topics=a,b` (comma-separated, deduplicated, order kept).
///
/// # Errors
/// [`TopicError`].
pub fn parse_topics(raw: &str) -> Result<Vec<Topic>, TopicError> {
    let mut out: Vec<Topic> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for name in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if name.len() > 120
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_'))
        {
            return Err(TopicError::Malformed(name.chars().take(60).collect()));
        }
        let parts: Vec<&str> = name.split(':').collect();
        let topic = match parts.as_slice() {
            ["staff", stream] if !stream.is_empty() => Topic {
                name: format!("staff:{stream}"),
                kind: "staff".to_owned(),
                id: None,
                rest: vec![(*stream).to_owned()],
            },
            [
                kind @ ("org" | "engagement" | "instance" | "provider" | "user"),
                id,
                rest @ ..,
            ] => {
                let id = Uuid::parse_str(id).map_err(|_| TopicError::Malformed(name.to_owned()))?;
                if rest.iter().any(|r| r.is_empty()) {
                    return Err(TopicError::Malformed(name.to_owned()));
                }
                let rest: Vec<String> = rest.iter().map(|r| (*r).to_owned()).collect();
                let mut canonical = format!("{kind}:{id}");
                for r in &rest {
                    canonical.push(':');
                    canonical.push_str(r);
                }
                Topic {
                    name: canonical,
                    kind: (*kind).to_owned(),
                    id: Some(id),
                    rest,
                }
            }
            _ => return Err(TopicError::Malformed(name.to_owned())),
        };
        if !seen.insert(topic.name.clone()) {
            continue;
        }
        if out.len() == MAX_TOPICS {
            return Err(TopicError::TooMany);
        }
        out.push(topic);
    }
    if out.is_empty() {
        return Err(TopicError::Empty);
    }
    Ok(out)
}

/// One event of a topic.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// The topic.
    pub topic: String,
    /// The topic's sequence number.
    pub seq: i64,
    /// The event name.
    pub event: String,
    /// When it was written.
    pub at: OffsetDateTime,
    /// The payload.
    pub data: Value,
}

impl Frame {
    /// The frame on the wire with its cursor as `id`: `data` is the payload with `topic` (and `at` when the
    /// payload has none of its own).
    #[must_use]
    pub fn sse(&self, cursor: &str) -> String {
        let mut d: Map<String, Value> = match &self.data {
            Value::Object(o) => o.clone(),
            other => {
                let mut m = Map::new();
                m.insert("value".to_owned(), other.clone());
                m
            }
        };
        d.insert("topic".to_owned(), Value::String(self.topic.clone()));
        d.entry("at".to_owned()).or_insert_with(|| {
            Value::String(
                self.at
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap_or_default(),
            )
        });
        format!(
            "id: {cursor}\nevent: {}\ndata: {}\n\n",
            self.event,
            Value::Object(d)
        )
    }
}

/// A control frame without an id (`denied`, `reset`).
#[must_use]
pub fn control(event: &str, data: &Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

/// The `denied` frame of a topic.
#[must_use]
pub fn denied(topic: &str, reason: &str) -> String {
    control("denied", &json!({ "topic": topic, "reason": reason }))
}

/// The heartbeat comment.
#[must_use]
pub fn heartbeat() -> &'static str {
    ": heartbeat\n\n"
}

fn sorted(topics: &[String]) -> Vec<&str> {
    let mut v: Vec<&str> = topics.iter().map(String::as_str).collect();
    v.sort_unstable();
    v
}

fn topics_digest(topics: &[String]) -> String {
    hex::encode(&Sha256::digest(sorted(topics).join(",").as_bytes())[..6])
}

/// The cursor of a connection's positions: `c1.<digest of its topics>.<seq per topic, topics sorted>` — the same
/// for the same topics in any order.
#[must_use]
pub fn encode_cursor(topics: &[String], positions: &BTreeMap<String, i64>) -> String {
    let mut c = format!("c1.{}", topics_digest(topics));
    for t in sorted(topics) {
        c.push('.');
        c.push_str(&positions.get(t).copied().unwrap_or(0).to_string());
    }
    c
}

/// The positions a cursor names, when it was made for exactly these topics.
#[must_use]
pub fn decode_cursor(cursor: &str, topics: &[String]) -> Option<BTreeMap<String, i64>> {
    let mut parts = cursor.split('.');
    if parts.next() != Some("c1") || parts.next()? != topics_digest(topics) {
        return None;
    }
    let seqs: Vec<i64> = parts
        .map(|p| p.parse::<i64>().ok().filter(|s| *s >= 0))
        .collect::<Option<_>>()?;
    if seqs.len() != topics.len() {
        return None;
    }
    Some(
        sorted(topics)
            .into_iter()
            .map(str::to_owned)
            .zip(seqs)
            .collect(),
    )
}

fn frame(r: &sqlx::postgres::PgRow) -> Result<Frame, sqlx::Error> {
    Ok(Frame {
        topic: r.try_get("topic")?,
        seq: r.try_get("seq")?,
        event: r.try_get("event_type")?,
        at: r.try_get("created_at")?,
        data: r.try_get("data")?,
    })
}

/// Where each topic stands now: the last sequence written (`0` for a topic nothing was written to).
///
/// # Errors
/// Database failures.
pub async fn positions(
    sys: &PgPool,
    topics: &[String],
) -> Result<BTreeMap<String, i64>, sqlx::Error> {
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT topic, last_seq FROM ops_topic_seq WHERE topic = ANY ($1)")
            .bind(topics)
            .fetch_all(sys)
            .await?;
    let mut out: BTreeMap<String, i64> = topics.iter().map(|t| (t.clone(), 0)).collect();
    for (t, s) in rows {
        out.insert(t, s);
    }
    Ok(out)
}

/// What a cursor leads to.
#[derive(Debug, Clone, PartialEq)]
pub enum Replay {
    /// The events after it, by topic and sequence.
    Frames(Vec<Frame>),
    /// Too old or too many: the client refetches.
    Reset,
}

/// The events after `from` on every topic (by sequence: nothing missed, nothing repeated), at most
/// [`REPLAY_MAX_PER_TOPIC`] per topic and [`REPLAY_MAX`] in all, none older than [`REPLAY_WINDOW_SECS`].
///
/// # Errors
/// Database failures.
pub async fn replay(sys: &PgPool, from: &BTreeMap<String, i64>) -> Result<Replay, sqlx::Error> {
    let (topics, after): (Vec<String>, Vec<i64>) =
        from.iter().map(|(t, s)| (t.clone(), *s)).unzip();
    let rows = sqlx::query(
        "SELECT topic, seq, event_type, data, created_at FROM ( \
           SELECT o.topic, o.seq, o.event_type, o.data, o.created_at, \
                  row_number() OVER (PARTITION BY o.topic ORDER BY o.seq) AS n \
           FROM ops_outbox o JOIN unnest($1::text[], $2::bigint[]) AS c(topic, after) ON o.topic = c.topic \
           WHERE o.seq > c.after) x \
         WHERE n <= $3 + 1 ORDER BY topic, seq",
    )
    .bind(&topics)
    .bind(&after)
    .bind(REPLAY_MAX_PER_TOPIC)
    .fetch_all(sys)
    .await?;
    let frames: Vec<Frame> = rows.iter().map(frame).collect::<Result<_, _>>()?;
    let mut per_topic: HashMap<&str, i64> = HashMap::new();
    for f in &frames {
        *per_topic.entry(f.topic.as_str()).or_default() += 1;
    }
    let too_old = frames
        .iter()
        .any(|f| OffsetDateTime::now_utc() - f.at > time::Duration::seconds(REPLAY_WINDOW_SECS));
    if too_old || frames.len() > REPLAY_MAX || per_topic.values().any(|n| *n > REPLAY_MAX_PER_TOPIC)
    {
        return Ok(Replay::Reset);
    }
    Ok(Replay::Frames(frames))
}

/// Why a stream cannot open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HubError {
    /// The user has [`MAX_STREAMS_PER_USER`] open.
    #[error("too many streams open for this user")]
    TooManyForUser,
    /// The process serves [`MAX_STREAMS`].
    #[error("this instance serves its maximum of streams")]
    Full,
}

struct Sub {
    user: Uuid,
    tx: mpsc::Sender<Frame>,
    /// The last sequence sent per topic.
    positions: HashMap<String, i64>,
}

#[derive(Default)]
struct HubState {
    subs: HashMap<u64, Sub>,
    next: u64,
    polling: bool,
}

/// The process's realtime hub: one poller, every connection a subscriber.
#[derive(Clone)]
pub struct Hub {
    sys: PgPool,
    state: Arc<Mutex<HubState>>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub").finish_non_exhaustive()
    }
}

/// A connection's subscription: its frames arrive on `rx`; dropping it leaves the hub.
#[derive(Debug)]
pub struct Subscription {
    id: u64,
    hub: Hub,
    /// The frames, in sequence per topic. Closed when the connection was too slow.
    pub rx: mpsc::Receiver<Frame>,
}

impl Subscription {
    /// Stops following one topic (its authorisation was revoked).
    pub fn drop_topic(&self, topic: &str) {
        if let Ok(mut st) = self.hub.state.lock()
            && let Some(sub) = st.subs.get_mut(&self.id)
        {
            sub.positions.remove(topic);
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Ok(mut st) = self.hub.state.lock() {
            st.subs.remove(&self.id);
        }
    }
}

impl Hub {
    /// A hub reading the outbox on `sys`.
    #[must_use]
    pub fn new(sys: PgPool) -> Self {
        Self {
            sys,
            state: Arc::new(Mutex::new(HubState::default())),
        }
    }

    /// How many streams are open (all users).
    #[must_use]
    pub fn streams(&self) -> usize {
        self.state.lock().map(|s| s.subs.len()).unwrap_or_default()
    }

    /// Follows `from`'s topics from `from`'s positions (events after them are delivered, in order per topic).
    ///
    /// # Errors
    /// [`HubError`] over a cap.
    pub fn subscribe(
        &self,
        user: Uuid,
        from: &BTreeMap<String, i64>,
    ) -> Result<Subscription, HubError> {
        let (tx, rx) = mpsc::channel(QUEUE);
        let start = {
            let mut st = self.state.lock().map_err(|_| HubError::Full)?;
            if st.subs.len() >= MAX_STREAMS {
                return Err(HubError::Full);
            }
            if st.subs.values().filter(|s| s.user == user).count() >= MAX_STREAMS_PER_USER {
                return Err(HubError::TooManyForUser);
            }
            st.next += 1;
            let id = st.next;
            st.subs.insert(
                id,
                Sub {
                    user,
                    tx,
                    positions: from.iter().map(|(t, s)| (t.clone(), *s)).collect(),
                },
            );
            let start = !st.polling;
            st.polling = true;
            (id, start)
        };
        if start.1 {
            let hub = self.clone();
            tokio::spawn(async move { hub.run().await });
        }
        Ok(Subscription {
            id: start.0,
            hub: self.clone(),
            rx,
        })
    }

    /// The poller: once a second, the events after the lowest position any subscriber holds on each topic, fanned
    /// out to the subscribers that have not had them. Stops when nobody follows anything.
    async fn run(self) {
        loop {
            tokio::time::sleep(Duration::from_millis(POLL_MILLIS)).await;
            let wanted: BTreeMap<String, i64> = {
                let Ok(mut st) = self.state.lock() else {
                    return;
                };
                if st.subs.is_empty() {
                    st.polling = false;
                    return;
                }
                let mut w: BTreeMap<String, i64> = BTreeMap::new();
                for sub in st.subs.values() {
                    for (t, s) in &sub.positions {
                        w.entry(t.clone())
                            .and_modify(|m| *m = (*m).min(*s))
                            .or_insert(*s);
                    }
                }
                w
            };
            if wanted.is_empty() {
                continue;
            }
            let Ok(frames) = self.read(&wanted).await else {
                continue; // a database hiccup: the next tick reads the same positions
            };
            if frames.is_empty() {
                continue;
            }
            let Ok(mut st) = self.state.lock() else {
                return;
            };
            let mut slow = Vec::new();
            for (id, sub) in &mut st.subs {
                for f in &frames {
                    let Some(pos) = sub.positions.get_mut(&f.topic) else {
                        continue;
                    };
                    if f.seq <= *pos {
                        continue;
                    }
                    if sub.tx.try_send(f.clone()).is_err() {
                        slow.push(*id);
                        break;
                    }
                    *pos = f.seq;
                }
            }
            for id in slow {
                st.subs.remove(&id); // its receiver closes: the connection resets and the client reconnects
            }
        }
    }

    async fn read(&self, wanted: &BTreeMap<String, i64>) -> Result<Vec<Frame>, sqlx::Error> {
        let (topics, after): (Vec<String>, Vec<i64>) =
            wanted.iter().map(|(t, s)| (t.clone(), *s)).unzip();
        let rows = sqlx::query(
            "SELECT o.topic, o.seq, o.event_type, o.data, o.created_at \
             FROM ops_outbox o JOIN unnest($1::text[], $2::bigint[]) AS c(topic, after) ON o.topic = c.topic \
             WHERE o.seq > c.after ORDER BY o.topic, o.seq LIMIT $3",
        )
        .bind(&topics)
        .bind(&after)
        .bind(POLL_BATCH)
        .fetch_all(&self.sys)
        .await?;
        rows.iter().map(frame).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_parse_canonically_and_refuse() {
        let id = Uuid::new_v4();
        let upper = id.simple().to_string().to_uppercase();
        let t = parse_topics(&format!(
            "org:{id}:instances, staff:jobs,org:{upper}:instances"
        ))
        .unwrap_or_default();
        assert_eq!(t.len(), 2, "a non-canonical id is the same topic");
        assert_eq!(t[0].name, format!("org:{id}:instances"));
        assert_eq!(
            (t[1].kind.as_str(), t[1].rest[0].as_str()),
            ("staff", "jobs")
        );
        let q = parse_topics(&format!("provider:{upper}:queue:all")).unwrap_or_default();
        assert_eq!(q[0].name, format!("provider:{id}:queue:all"));
        assert_eq!(parse_topics(""), Err(TopicError::Empty));
        assert!(matches!(
            parse_topics("org:nope:instances"),
            Err(TopicError::Malformed(_))
        ));
        assert!(matches!(
            parse_topics("webhooks:org:x"),
            Err(TopicError::Malformed(_))
        ));
        assert!(matches!(
            parse_topics(&format!("org:{id}::x")),
            Err(TopicError::Malformed(_))
        ));
        assert!(matches!(
            parse_topics("org:a b"),
            Err(TopicError::Malformed(_))
        ));
        let many: Vec<String> = (0..21)
            .map(|_| format!("org:{}:instances", Uuid::new_v4()))
            .collect();
        assert_eq!(parse_topics(&many.join(",")), Err(TopicError::TooMany));
    }

    #[test]
    fn cursors_round_trip_for_their_topics_only() {
        let topics = vec!["org:a:instances".to_owned(), "staff:jobs".to_owned()];
        let pos: BTreeMap<String, i64> = [
            ("org:a:instances".to_owned(), 7),
            ("staff:jobs".to_owned(), 0),
        ]
        .into();
        let c = encode_cursor(&topics, &pos);
        assert_eq!(decode_cursor(&c, &topics), Some(pos.clone()));
        let reordered = vec!["staff:jobs".to_owned(), "org:a:instances".to_owned()];
        assert_eq!(
            decode_cursor(&c, &reordered),
            Some(pos.clone()),
            "the topics' order does not matter"
        );
        assert_eq!(decode_cursor(&c, &topics[..1]), None, "other topics");
        assert_eq!(decode_cursor("01J8ZQ", &topics), None);
        assert_eq!(decode_cursor(&format!("{c}.9"), &topics), None);
    }

    #[test]
    fn frames_on_the_wire() {
        let at =
            OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap_or_else(|_| unreachable!());
        let f = Frame {
            topic: "org:x:instances".to_owned(),
            seq: 3,
            event: "instance.state".to_owned(),
            at,
            data: json!({ "instance_id": "i1", "state": "paused" }),
        };
        let s = f.sse("c1.abc.3");
        assert!(s.starts_with("id: c1.abc.3\nevent: instance.state\ndata: {"));
        assert!(s.ends_with("}\n\n"));
        assert!(
            s.contains("\"topic\":\"org:x:instances\"")
                && s.contains("\"at\":\"2027-01-15T08:00:00Z\"")
        );
        let own_at = Frame {
            data: json!({ "at": "then" }),
            ..f.clone()
        }
        .sse("c");
        assert!(
            own_at.contains("\"at\":\"then\""),
            "a payload's own `at` is kept"
        );
        let scalar = Frame {
            data: json!(5),
            ..f
        }
        .sse("c");
        assert!(scalar.contains("\"value\":5"));
        let d = denied("t", "scope");
        assert!(d.starts_with("event: denied\ndata: {") && d.contains("\"reason\":\"scope\""));
    }
}
