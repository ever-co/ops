// SPDX-License-Identifier: Apache-2.0
//! Realtime (`GET /rt/sse`, api-spec §10), the stream's status and media type checked against
//! `/v1/openapi.json`.
//!
//! Covers: a member follows its org's topics and receives the outbox events as `id` / `event` / `data` frames; every
//! topic is authorised against the session — another org's topic, another user's notifications, a staff stream on a
//! customer session, a topic no stream has, another provider's queue and an engagement of another tenant get `event:
//! denied` — and a malformed list is `422`; `Last-Event-ID` replays what was missed (an unknown id is `event:
//! reset`); a removed membership and a sign-out end the topics they covered (`denied`) at the next check; provider
//! topics need the provider's scope (and its factor), staff streams their staff scope. Known-bad controls: a key, no
//! credential.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::body::Body;
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Req};
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use uuid::Uuid;

fn expect_code(answer: &Answer, status: StatusCode, code: &str, what: &str) -> Result<()> {
    ensure!(
        answer.status == status && answer.json["code"] == code,
        "{what}: expected {status} `{code}`, got {} {}",
        answer.status,
        answer.json
    );
    Ok(())
}

/// One frame of the stream.
#[derive(Debug, Default, Clone)]
struct Received {
    id: Option<String>,
    name: String,
    data: Value,
}

/// The frames of an open stream.
struct Frames {
    body: axum::body::BodyDataStream,
    buf: String,
}

impl Frames {
    fn new(body: Body) -> Self {
        Self {
            body: body.into_data_stream(),
            buf: String::new(),
        }
    }

    /// The next event frame (comments and `retry` skipped), `None` when the stream ended.
    async fn next(&mut self, within: Duration) -> Result<Option<Received>> {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            if let Some(i) = self.buf.find("\n\n") {
                let raw: String = self.buf.drain(..i + 2).collect();
                let mut ev = Received::default();
                for line in raw.lines() {
                    if let Some(v) = line.strip_prefix("id: ") {
                        ev.id = Some(v.to_owned());
                    } else if let Some(v) = line.strip_prefix("event: ") {
                        v.clone_into(&mut ev.name);
                    } else if let Some(v) = line.strip_prefix("data: ") {
                        ev.data = serde_json::from_str(v)?;
                    }
                }
                if ev.name.is_empty() {
                    continue;
                }
                return Ok(Some(ev));
            }
            let chunk = tokio::time::timeout_at(deadline, self.body.next())
                .await
                .map_err(|_| anyhow!("no frame within {within:?}"))?;
            match chunk {
                None => return Ok(None),
                Some(Ok(b)) => self.buf.push_str(&String::from_utf8_lossy(&b)),
                Some(Err(e)) => bail!("stream: {e}"),
            }
        }
    }

    /// Frames until one matches `pick` (others are returned too, in order).
    async fn until(
        &mut self,
        within: Duration,
        pick: impl Fn(&Received) -> bool,
    ) -> Result<Vec<Received>> {
        let mut seen = Vec::new();
        loop {
            let ev = self
                .next(within)
                .await?
                .with_context(|| format!("the stream ended before the frame; saw {seen:?}"))?;
            let hit = pick(&ev);
            seen.push(ev);
            if hit {
                return Ok(seen);
            }
        }
    }
}

async fn open(api: &Api, topics: &str, req: Req) -> Result<Frames> {
    let (status, headers, body) = api.open(&format!("/rt/sse?topics={topics}"), req).await?;
    ensure!(
        status == StatusCode::OK
            && headers.get("content-type").is_some_and(|v| v
                .to_str()
                .unwrap_or_default()
                .starts_with("text/event-stream")),
        "an event stream"
    );
    Ok(Frames::new(body))
}

fn denied_topics(frames: &[Received]) -> Vec<(String, String)> {
    frames
        .iter()
        .filter(|f| f.name == "denied")
        .map(|f| {
            (
                f.data["topic"].as_str().unwrap_or_default().to_owned(),
                f.data["reason"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn topics_are_authorised_replayed_and_revoked() -> Result<()> {
    let api = Api::with_env(&[("EVER_OPS_RT_REAUTH_SECS", "1")]).await?;
    let t = api.world.t.clone();
    let (org_a, org_b) = (t.org_a, t.org_b);
    let owner = api.sign_in(&t.org_a_owner.1, "web").await?;
    let wait = Duration::from_secs(8);

    // ── refusals before the stream ────────────────────────────────────────────────────────────────
    expect_code(
        &api.get("/rt/sse?topics=webhooks:org:x", Req::as_(&owner))
            .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a malformed topic (control)",
    )?;
    expect_code(
        &api.get(
            &format!("/rt/sse?topics=org:{org_a}:instances"),
            Req::anonymous(),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
        "no credential (control)",
    )?;
    let key = api
        .post(
            &format!("/v1/client/orgs/{org_a}/api-keys"),
            Req::as_(&owner)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["instances:read"] })),
        )
        .await?;
    let key = key.json["key"].as_str().context("key")?.to_owned();
    expect_code(
        &api.get(
            &format!("/rt/sse?topics=org:{org_a}:instances"),
            Req::as_(&key),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "a key (control)",
    )?;

    // ── a member's stream: its topic allowed, every other one denied ──────────────────────────────
    let other_user = Uuid::new_v4();
    let b_team: Uuid = sqlx::query_scalar("SELECT id FROM engagements WHERE code = 'FX-B-02'")
        .fetch_one(&api.sys)
        .await?;
    let topics = format!(
        "org:{org_a}:instances,org:{org_b}:instances,staff:jobs,user:{other_user}:notifications,\
         org:{org_a}:nope,engagement:{b_team}:time-logs,provider:{}:queue:all",
        t.provider_a
    );
    let mut s = open(&api, &topics, Req::as_(&owner)).await?;
    let instance: Uuid = sqlx::query_scalar(
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id \
         WHERE e.code = 'FX-A-01' ORDER BY i.id LIMIT 1",
    )
    .fetch_one(&api.sys)
    .await?;
    let paused = api
        .post(
            &format!("/v1/client/instances/{instance}/pause"),
            Req::as_(&owner).idem().json(json!({})),
        )
        .await?;
    ensure!(
        paused.status == StatusCode::ACCEPTED,
        "pause: {}",
        paused.json
    );
    let frames = s.until(wait, |f| f.name == "instance.state").await?;
    let denied = denied_topics(&frames);
    let expect_denied = [
        (format!("org:{org_b}:instances"), "not_allowed"),
        ("staff:jobs".to_owned(), "not_allowed"),
        (format!("user:{other_user}:notifications"), "not_allowed"),
        (format!("org:{org_a}:nope"), "unknown_topic"),
        (format!("engagement:{b_team}:time-logs"), "not_allowed"),
        (
            format!("provider:{}:queue:all", t.provider_a),
            "not_allowed",
        ),
    ];
    for (topic, reason) in &expect_denied {
        ensure!(
            denied.iter().any(|(t2, r)| t2 == topic && r == reason),
            "{topic} denied ({reason}) (control): {denied:?}"
        );
    }
    let first = frames.last().context("the pause frame")?.clone();
    ensure!(
        first.data["instance_id"] == instance.to_string()
            && first.data["topic"] == format!("org:{org_a}:instances")
            && first.data["at"].is_string()
            && first.id.is_some(),
        "{first:?}"
    );
    drop(s);

    // ── Last-Event-ID: what was missed is replayed; an unknown id resets ──────────────────────────
    let resumed = api
        .post(
            &format!("/v1/client/instances/{instance}/resume"),
            Req::as_(&owner).idem().json(json!({})),
        )
        .await?;
    ensure!(resumed.status.is_success(), "resume: {}", resumed.json);
    let mut s = open(
        &api,
        &format!("org:{org_a}:instances"),
        Req::as_(&owner).header("last-event-id", first.id.as_deref().unwrap_or_default()),
    )
    .await?;
    let replayed = s.next(wait).await?.context("a replayed frame")?;
    ensure!(
        replayed.name == "instance.state"
            && replayed.data["instance_id"] == instance.to_string()
            && replayed.id != first.id,
        "the missed resume is replayed: {replayed:?}"
    );
    drop(s);
    let mut s = open(
        &api,
        &format!("org:{org_a}:instances"),
        Req::as_(&owner).header("last-event-id", "01ZZZZZZZZZZZZZZZZZZZZZZZZ"),
    )
    .await?;
    let reset = s.next(wait).await?.context("reset")?;
    ensure!(reset.name == "reset", "an unknown id resets: {reset:?}");
    drop(s);

    // ── revocation: a removed membership and a sign-out end their topics ──────────────────────────
    let member = {
        let mut c = api.sys.acquire().await?;
        let u = ever_ops_domain_identities::ensure_user(&mut c, "member-rt@example.test", "Member")
            .await?;
        sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'member')")
            .bind(org_a)
            .bind(u)
            .execute(&mut *c)
            .await?;
        drop(c);
        (u, api.sign_in("member-rt@example.test", "web").await?)
    };
    let mut s = open(&api, &format!("org:{org_a}:approvals"), Req::as_(&member.1)).await?;
    sqlx::query("UPDATE memberships SET archived_at = now() WHERE org_id = $1 AND user_id = $2")
        .bind(org_a)
        .bind(member.0)
        .execute(&api.sys)
        .await?;
    let gone = s.until(wait, |f| f.name == "denied").await?;
    ensure!(
        denied_topics(&gone)
            .first()
            .is_some_and(|(_, r)| r == "not_allowed")
            && s.next(wait).await?.is_none(),
        "a removed member's topic is denied and the stream ends: {gone:?}"
    );
    let mut s = open(&api, &format!("org:{org_a}:approvals"), Req::as_(&owner)).await?;
    let out = api.post("/v1/auth/sign-out", Req::as_(&owner)).await?;
    ensure!(out.status == StatusCode::NO_CONTENT, "sign out");
    let gone = s.until(wait, |f| f.name == "denied").await?;
    ensure!(
        denied_topics(&gone)
            .first()
            .is_some_and(|(_, r)| r == "signed_out"),
        "a signed-out session's topics are denied: {gone:?}"
    );

    // ── the provider's and the staff's topics ─────────────────────────────────────────────────────
    let powner = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&powner, "/v1/provider/2fa").await?;
    let a_team: Uuid = sqlx::query_scalar("SELECT id FROM engagements WHERE code = 'FX-A-02'")
        .fetch_one(&api.sys)
        .await?;
    let mut s = open(
        &api,
        &format!(
            "provider:{}:queue:all,provider:{}:queue:all,engagement:{a_team}:time-logs,provider:{}:nope",
            t.provider_a, t.provider_b, t.provider_a
        ),
        Req::as_(&powner),
    )
    .await?;
    let mut denied = Vec::new();
    for _ in 0..2 {
        if let Some(f) = s.next(wait).await? {
            denied.push(f);
        }
    }
    let denied = denied_topics(&denied);
    ensure!(
        denied.contains(&(
            format!("provider:{}:queue:all", t.provider_b),
            "not_allowed".to_owned()
        )) && denied.contains(&(
            format!("provider:{}:nope", t.provider_a),
            "unknown_topic".to_owned()
        )) && denied.len() == 2,
        "the provider follows its queue and its engagement's time logs, not another provider's: {denied:?}"
    );
    drop(s);
    api.make_staff("ops-rt@ever.example.test", &["platform.engagements.write"])
        .await?;
    let staff = api.sign_in("ops-rt@ever.example.test", "admin").await?;
    api.second_factor(&staff, "/v1/staff/2fa").await?;
    let mut s = open(
        &api,
        &format!("staff:engagements,staff:jobs,org:{org_a}:instances"),
        Req::as_(&staff),
    )
    .await?;
    let mut frames = Vec::new();
    for _ in 0..2 {
        if let Some(f) = s.next(wait).await? {
            frames.push(f);
        }
    }
    let denied = denied_topics(&frames);
    ensure!(
        denied.contains(&("staff:jobs".to_owned(), "not_allowed".to_owned()))
            && denied.contains(&(format!("org:{org_a}:instances"), "not_allowed".to_owned()))
            && denied.len() == 2,
        "staff follow the streams of their scopes only: {denied:?}"
    );
    // the provider asks to end FX-A-02: staff:engagements carries it
    let asked = api
        .post(
            &format!("/v1/provider/agency-a/engagements/{a_team}/end-request"),
            Req::as_(&powner).json(json!({ "message": "realtime test" })),
        )
        .await?;
    ensure!(
        asked.status == StatusCode::ACCEPTED,
        "end request: {}",
        asked.json
    );
    let got = s
        .until(wait, |f| f.name == "engagement.end_requested")
        .await?;
    ensure!(
        got.last()
            .is_some_and(|f| f.data["topic"] == "staff:engagements"),
        "{got:?}"
    );

    // ── coverage ──────────────────────────────────────────────────────────────────────────────────
    let uncovered = api
        .contract
        .uncovered_where(|o| o.template.starts_with("/rt/"));
    ensure!(uncovered.is_empty(), "never exercised: {uncovered:?}");
    api.world.db.drop_database().await?;
    Ok(())
}

async fn emit(api: &Api, topic: &str, n: i64) -> Result<()> {
    let mut c = api.sys.acquire().await?;
    ever_ops_db::events::emit(&mut c, topic, "test.event", &json!({ "n": n })).await?;
    Ok(())
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cursors_replay_every_topic_and_limits_hold() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let org_a = t.org_a;
    let owner = api.sign_in(&t.org_a_owner.1, "web").await?;
    let wait = Duration::from_secs(8);
    let (inst, appr) = (
        format!("org:{org_a}:instances"),
        format!("org:{org_a}:approvals"),
    );

    // ── a cursor replays what was missed on every topic, once ─────────────────────────────────────
    let mut s = open(&api, &format!("{inst},{appr}"), Req::as_(&owner)).await?;
    emit(&api, &inst, 1).await?;
    emit(&api, &appr, 1).await?;
    let mut got = Vec::new();
    while got.len() < 2 {
        got.push(s.next(wait).await?.context("a frame")?);
    }
    let cursor = got.last().and_then(|f| f.id.clone()).context("a cursor")?;
    ensure!(cursor.starts_with("c1."), "{cursor}");
    drop(s);
    emit(&api, &inst, 2).await?;
    emit(&api, &appr, 2).await?;
    let mut s = open(
        &api,
        &format!("{appr},{inst}"),
        Req::as_(&owner).header("last-event-id", &cursor),
    )
    .await?;
    let mut replayed = Vec::new();
    while replayed.len() < 2 {
        replayed.push(s.next(wait).await?.context("a replayed frame")?);
    }
    ensure!(
        replayed.iter().all(|f| f.data["n"] == 2)
            && replayed.iter().any(|f| f.data["topic"] == inst.as_str())
            && replayed.iter().any(|f| f.data["topic"] == appr.as_str()),
        "both topics replayed after the cursor, nothing twice: {replayed:?}"
    );
    ensure!(
        s.next(Duration::from_secs(2)).await.is_err(),
        "no repeat of an event already received"
    );
    drop(s);
    // a cursor ahead of the topics, or of other topics, resets
    let ahead = format!("{}.999999", cursor.rsplit_once('.').map_or("", |(a, _)| a));
    for (c, what) in [
        (ahead.as_str(), "a cursor ahead"),
        ("c1.000000000000.1.1", "a cursor of other topics"),
    ] {
        let mut s = open(
            &api,
            &format!("{inst},{appr}"),
            Req::as_(&owner).header("last-event-id", c),
        )
        .await?;
        let first = s.next(wait).await?.context("reset")?;
        ensure!(first.name == "reset", "{what} resets (control): {first:?}");
    }

    // ── a topic named with a non-canonical id is the same topic ───────────────────────────────────
    let upper = org_a.simple().to_string().to_uppercase();
    let mut s = open(&api, &format!("org:{upper}:instances"), Req::as_(&owner)).await?;
    emit(&api, &inst, 3).await?;
    let frame = s.next(wait).await?.context("a frame")?;
    ensure!(
        frame.data["n"] == 3 && frame.data["topic"] == inst.as_str(),
        "{frame:?}"
    );
    drop(s);

    // ── refusals and limits ───────────────────────────────────────────────────────────────────────
    expect_code(
        &api.get("/rt/sse", Req::as_(&owner)).await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "no topics (control)",
    )?;
    let mut open_streams = Vec::new();
    for _ in 0..5 {
        open_streams.push(open(&api, &inst, Req::as_(&owner)).await?);
    }
    expect_code(
        &api.get(&format!("/rt/sse?topics={inst}"), Req::as_(&owner))
            .await?,
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_streams",
        "a sixth stream of one person (control)",
    )?;
    drop(open_streams);

    // ── an operator: the queue with the factor, never the catalogue ───────────────────────────────
    sqlx::query("UPDATE providers SET operator_totp_required = true WHERE id = $1")
        .bind(t.provider_a)
        .execute(&api.sys)
        .await?;
    let op = {
        let mut c = api.sys.acquire().await?;
        let u = ever_ops_domain_identities::ensure_user(&mut c, "op-rt@example.test", "Op").await?;
        sqlx::query(
            "INSERT INTO provider_members (provider_id, user_id, role, person_id) \
             SELECT $1, $2, 'operator', id FROM people WHERE slug = 'fx-a-op'",
        )
        .bind(t.provider_a)
        .bind(u)
        .execute(&mut *c)
        .await?;
        drop(c);
        api.sign_in("op-rt@example.test", "web").await?
    };
    let queue = format!("provider:{}:queue:all", t.provider_a);
    let catalog = format!("provider:{}:catalog", t.provider_a);
    let mut s = open(&api, &format!("{queue},{catalog}"), Req::as_(&op)).await?;
    let mut denied = Vec::new();
    while let Some(frame) = s.next(wait).await? {
        denied.push(frame);
    }
    ensure!(
        denied_topics(&denied).len() == 2,
        "an operator without the factor follows nothing (control): {denied:?}"
    );
    api.second_factor(&op, "/v1/provider/2fa").await?;
    let mut s = open(&api, &format!("{queue},{catalog}"), Req::as_(&op)).await?;
    let first = s.next(wait).await?.context("denied")?;
    ensure!(
        denied_topics(std::slice::from_ref(&first))
            == vec![(catalog.clone(), "not_allowed".to_owned())],
        "the operator follows the queue, not the catalogue: {first:?}"
    );
    emit(&api, &queue, 1).await?;
    let frame = s.next(wait).await?.context("a queue frame")?;
    ensure!(frame.data["topic"] == queue.as_str(), "{frame:?}");
    drop(s);

    // ── staff without a factor follow nothing ─────────────────────────────────────────────────────
    api.make_staff("ops-nf@ever.example.test", &["platform.engagements.write"])
        .await?;
    let staff = api.sign_in("ops-nf@ever.example.test", "admin").await?;
    let mut s = open(&api, "staff:engagements", Req::as_(&staff)).await?;
    let first = s.next(wait).await?.context("denied")?;
    ensure!(
        first.name == "denied" && s.next(wait).await?.is_none(),
        "staff without a factor (control): {first:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
