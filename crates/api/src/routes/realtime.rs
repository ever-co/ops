// SPDX-License-Identifier: Apache-2.0
//! `GET /rt/sse` (api-spec §10): server-sent events of the topics a signed-in person may read. Each topic is
//! authorised against the session (memberships, provider roles with their factor, staff scopes); a refused topic
//! gets `event: denied` and is not followed. The frames come from the process's realtime hub (one outbox poller for
//! every connection, `ever-ops-realtime`); a frame's `id` is a cursor of the connection's positions, so
//! `Last-Event-ID` replays exactly what was missed on every topic (else `event: reset`). A heartbeat every 25
//! seconds; every 30 seconds the session (read-only: a stream never keeps an idle session alive) and the topics are
//! checked again, so a sign-out, a removed membership or a lost scope ends the topics it covered.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use ever_ops_auth::{AuthError, Origin, SessionContext};
use ever_ops_realtime::{Frame, HubError, Replay, Subscription, Topic};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{PROVIDER_FACTOR_WINDOW, SignedIn, role_needs_factor, scopes_of_roles};
use crate::problem::Problem;

/// A connection lives at most an hour; the client reconnects with `Last-Event-ID`.
const MAX_CONNECTION: Duration = Duration::from_secs(3_600);

/// `?topics=a,b`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct SseQuery {
    /// Comma-separated topics (api-spec §10), at most 20.
    topics: Option<String>,
}

/// The staff streams and the scope each needs (api-spec §10; `engagements` carries the providers' end requests).
const STAFF_STREAMS: [(&str, &str); 10] = [
    ("jobs", "platform.queue.manage"),
    ("provisioning", "platform.provisioning.run"),
    ("sync", "platform.sync.run"),
    ("billing", "platform.billing.read"),
    ("moderation", "platform.catalog.moderate"),
    ("imports", "platform.import.run"),
    ("leads", "platform.engagements.write"),
    ("engagements", "platform.engagements.write"),
    ("providers", "platform.providers.read"),
    ("incidents", "platform.incidents.manage"),
];

/// The scope a provider topic needs (`provider:{p}:<rest>`, the spec table only).
fn provider_scope(rest: &[String]) -> Option<&'static str> {
    match rest
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["queue", "all"] | ["slots"] => Some("provider.console.operate"),
        ["catalog"] => Some("provider.catalog.write"),
        ["engagements"] => Some("provider.engagements.read"),
        ["leads"] => Some("provider.engagements.write"),
        ["payouts"] => Some("provider.payouts.read"),
        _ => None,
    }
}

/// A person's view of a provider: the roles' scopes, `None` when not a member or the factor is missing.
async fn provider_scopes(
    sys: &PgPool,
    ctx: &SessionContext,
    provider: Uuid,
) -> Result<Option<std::collections::BTreeSet<&'static str>>, Problem> {
    let roles = ctx.principal.provider_roles_in(provider);
    if roles.is_empty() {
        return Ok(None);
    }
    let totp_required: bool = sqlx::query_scalar(
        "/* tenancy: a provider setting read to authorise a realtime topic */ \
             SELECT operator_totp_required FROM providers WHERE id = $1",
    )
    .bind(provider)
    .fetch_optional(sys)
    .await?
    .unwrap_or(true);
    if roles.iter().any(|r| role_needs_factor(r, totp_required)) {
        let fresh = ctx.factor_enrolled
            && ctx
                .factor_presented_at
                .is_some_and(|t| time::OffsetDateTime::now_utc() - t <= PROVIDER_FACTOR_WINDOW);
        if !fresh {
            return Ok(None);
        }
    }
    Ok(Some(scopes_of_roles(&roles)))
}

/// Whether the session may read `topic`: `None` when it may, else the `denied` reason (`not_allowed` never says
/// whether the subject exists; `unknown_topic` for a name no stream has).
#[allow(
    clippy::too_many_lines,
    reason = "one arm per topic family of the spec table, kept together"
)]
async fn authorize(
    sys: &PgPool,
    ctx: &SessionContext,
    t: &Topic,
) -> Result<Option<&'static str>, Problem> {
    const NO: Option<&str> = Some("not_allowed");
    const UNKNOWN: Option<&str> = Some("unknown_topic");
    let rest: Vec<&str> = t.rest.iter().map(String::as_str).collect();
    if ctx.origin == Origin::Admin {
        if t.kind != "staff" {
            return Ok(NO);
        }
        let Some((_, scope)) = STAFF_STREAMS.iter().find(|(s, _)| rest == [*s]) else {
            return Ok(UNKNOWN);
        };
        let factor = ctx.factor_enrolled && ctx.factor_presented_at.is_some();
        return Ok((!(factor && ctx.principal.has_staff_scope(scope))).then_some("not_allowed"));
    }
    let Some(id) = t.id else {
        return Ok(NO); // staff topics on a customer / provider session
    };
    let org_role = |org: Uuid| ctx.principal.org_role(org).filter(|r| *r != "staff");
    Ok(match t.kind.as_str() {
        "user" => match rest.as_slice() {
            ["notifications"] => (id != ctx.principal.user_id).then_some("not_allowed"),
            _ => UNKNOWN,
        },
        "org" => match (rest.as_slice(), org_role(id)) {
            (
                [
                    "instances" | "approvals" | "diary" | "hours" | "connections" | "trial"
                    | "members",
                ],
                Some(_),
            ) => None,
            (["exports"], Some(role)) => (role != "owner").then_some("not_allowed"),
            (
                [
                    "instances" | "approvals" | "diary" | "hours" | "connections" | "trial"
                    | "members" | "exports",
                ],
                None,
            ) => NO,
            _ => UNKNOWN,
        },
        "engagement" => {
            if !matches!(rest.as_slice(), ["time-logs" | "gate" | "team"]) {
                return Ok(UNKNOWN);
            }
            let row: Option<(Uuid, Uuid)> = sqlx::query_as(
                "/* tenancy: authorising a realtime topic on the system pool */ \
                 SELECT org_id, provider_id FROM engagements WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(sys)
            .await?;
            match row {
                None => NO,
                Some((org, _)) if org_role(org).is_some() => None,
                Some((_, provider)) => match provider_scopes(sys, ctx, provider).await? {
                    Some(s) if s.contains("provider.engagements.read") => None,
                    _ => NO,
                },
            }
        }
        "instance" => {
            if !matches!(rest.as_slice(), ["diary" | "events"]) {
                return Ok(UNKNOWN);
            }
            let row: Option<(Uuid, Uuid)> = sqlx::query_as(
                "/* tenancy: authorising a realtime topic on the system pool */ \
                 SELECT org_id, provider_id FROM agent_instances WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(sys)
            .await?;
            match (rest.as_slice(), row) {
                (_, None) => NO,
                (["diary"], Some((org, _))) => org_role(org).is_none().then_some("not_allowed"),
                // the full event stream is the console's; the customer's client-safe subset comes with the link
                (_, Some((_, provider))) => match provider_scopes(sys, ctx, provider).await? {
                    Some(s) if s.contains("provider.console.operate") => None,
                    _ => NO,
                },
            }
        }
        "provider" => {
            let Some(scope) = provider_scope(&t.rest) else {
                return Ok(UNKNOWN);
            };
            match provider_scopes(sys, ctx, id).await? {
                Some(s) if s.contains(scope) => None,
                _ => NO,
            }
        }
        _ => UNKNOWN,
    })
}

/// One connection's state.
struct Conn {
    sys: PgPool,
    token: String,
    sub: Subscription,
    /// The topics the cursor covers (those allowed at connect, in order).
    order: Vec<String>,
    /// The topics still followed.
    live: Vec<Topic>,
    positions: BTreeMap<String, i64>,
    pending: VecDeque<String>,
    opened: Instant,
    last_beat: Instant,
    last_auth: Instant,
    reauth: Duration,
    done: bool,
}

impl Conn {
    fn push(&mut self, f: &Frame) {
        if !self.live.iter().any(|t| t.name == f.topic) {
            return; // a topic revoked meanwhile
        }
        if let Some(p) = self.positions.get_mut(&f.topic) {
            *p = (*p).max(f.seq);
        }
        let cursor = ever_ops_realtime::encode_cursor(&self.order, &self.positions);
        self.pending.push_back(f.sse(&cursor));
    }

    /// Checks the session (read-only) and every followed topic again; a refused topic gets `denied` and is
    /// dropped. A database hiccup keeps everything until the next check.
    async fn reauthorize(&mut self) {
        self.last_auth = Instant::now();
        let ctx = match ever_ops_auth::check_session(&self.sys, &self.token).await {
            Ok(ctx) => ctx,
            Err(AuthError::Db(_)) => return,
            Err(_) => {
                for t in &self.live {
                    self.pending
                        .push_back(ever_ops_realtime::denied(&t.name, "signed_out"));
                }
                self.live.clear();
                self.done = true;
                return;
            }
        };
        let mut kept = Vec::with_capacity(self.live.len());
        for t in std::mem::take(&mut self.live) {
            if let Ok(Some(reason)) = authorize(&self.sys, &ctx, &t).await {
                self.sub.drop_topic(&t.name);
                self.pending
                    .push_back(ever_ops_realtime::denied(&t.name, reason));
            } else {
                kept.push(t);
            }
        }
        self.live = kept;
        if self.live.is_empty() {
            self.done = true;
        }
    }

    /// The next chunk to send, or `None` when the stream ends.
    async fn next(mut self) -> Option<(Result<String, std::convert::Infallible>, Self)> {
        loop {
            if let Some(chunk) = self.pending.pop_front() {
                return Some((Ok(chunk), self));
            }
            if self.done || self.opened.elapsed() >= MAX_CONNECTION {
                return None;
            }
            if self.last_auth.elapsed() >= self.reauth {
                self.reauthorize().await;
                continue;
            }
            let heartbeat = Duration::from_secs(ever_ops_realtime::HEARTBEAT_SECS);
            let until = (self.last_beat + heartbeat).min(self.last_auth + self.reauth);
            match tokio::time::timeout_at(until.into(), self.sub.rx.recv()).await {
                Ok(Some(f)) => {
                    self.push(&f);
                    self.last_beat = Instant::now();
                }
                Ok(None) => {
                    // too slow for the hub: the client reconnects and replays
                    self.pending.push_back(ever_ops_realtime::control(
                        "reset",
                        &json!({ "reason": "too_slow" }),
                    ));
                    self.done = true;
                }
                Err(_) => {
                    if self.last_beat.elapsed() >= heartbeat {
                        self.pending
                            .push_back(ever_ops_realtime::heartbeat().to_owned());
                        self.last_beat = Instant::now();
                    }
                }
            }
        }
    }
}

/// Server-sent events of the requested topics (a session; keys are refused). `?topics=a,b` (at most 20; `422`
/// missing or malformed); a topic the session may not read gets `event: denied {topic, reason}`; `Last-Event-ID`
/// (a frame's cursor id) replays what was missed, at most 5 minutes and 500 events a topic back (else `event:
/// reset`); heartbeat comments every 25 s; the stream ends after an hour or when no topic is left. At most 5 streams
/// per person (`429 too_many_streams`).
#[utoipa::path(get, path = "/rt/sse", tag = "realtime", security(("session" = [])), params(SseQuery,
        ("Last-Event-ID" = Option<String>, Header, description = "The id (cursor) of the last frame received")),
    responses((status = 200, description = "An event stream", content_type = "text/event-stream", body = String),
              (status = 401, body = Problem), (status = 403, body = Problem), (status = 422, body = Problem),
              (status = 429, body = Problem), (status = 503, body = Problem)))]
#[allow(
    clippy::too_many_lines,
    reason = "authorise, replay, subscribe and stream in the order the spec states them"
)]
pub(crate) async fn sse(
    State(state): State<ApiState>,
    signed: SignedIn,
    headers: HeaderMap,
    Query(q): Query<SseQuery>,
) -> Result<Response, Problem> {
    let raw = q
        .topics
        .ok_or_else(|| Problem::invalid("topics", "required", "name the topics (?topics=a,b)"))?;
    let topics = ever_ops_realtime::parse_topics(&raw)
        .map_err(|e| Problem::invalid("topics", "invalid", e.to_string()))?;
    let sys = state.inner.sys.clone();
    let mut pending: VecDeque<String> = VecDeque::new();
    pending.push_back("retry: 3000\n\n".to_owned());
    let mut allowed = Vec::new();
    for t in topics {
        match authorize(&sys, &signed.ctx, &t).await? {
            None => allowed.push(t),
            Some(reason) => pending.push_back(ever_ops_realtime::denied(&t.name, reason)),
        }
    }
    let order: Vec<String> = allowed.iter().map(|t| t.name.clone()).collect();
    let now_positions = ever_ops_realtime::positions(&sys, &order).await?;
    let cursor = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty() && v.len() <= 512);
    let mut positions = now_positions.clone();
    let mut replayed: Vec<Frame> = Vec::new();
    if let Some(c) = cursor.filter(|_| !order.is_empty()) {
        match ever_ops_realtime::decode_cursor(c, &order) {
            // a cursor ahead of the topic (an id from another database) is not trusted
            Some(from)
                if from
                    .iter()
                    .all(|(t, s)| now_positions.get(t).is_some_and(|n| s <= n)) =>
            {
                match ever_ops_realtime::replay(&sys, &from).await? {
                    Replay::Frames(frames) => {
                        positions = from;
                        replayed = frames;
                    }
                    Replay::Reset => {
                        pending.push_back(ever_ops_realtime::control(
                            "reset",
                            &json!({ "topics": order }),
                        ));
                    }
                }
            }
            _ => pending.push_back(ever_ops_realtime::control(
                "reset",
                &json!({ "topics": order }),
            )),
        }
    }
    let sub = if order.is_empty() {
        None
    } else {
        // the live stream starts where the replay ends (the hub sends what comes after these positions)
        let mut start = positions.clone();
        for f in &replayed {
            if let Some(p) = start.get_mut(&f.topic) {
                *p = (*p).max(f.seq);
            }
        }
        Some(
            state
                .inner
                .realtime
                .subscribe(signed.ctx.principal.user_id, &start)
                .map_err(|e| match e {
                    HubError::TooManyForUser => Problem::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        "too_many_streams",
                        "At most 5 open streams per person; close one first",
                    ),
                    HubError::Full => Problem::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "unavailable",
                        "This instance serves its maximum of streams; retry shortly",
                    ),
                })?,
        )
    };
    let Some(sub) = sub else {
        // nothing to follow: the denials, then the end
        let body: String = pending.into_iter().collect();
        return Ok(sse_response(Body::from(body)));
    };
    let now = Instant::now();
    let mut conn = Conn {
        sys,
        token: signed.token,
        sub,
        live: allowed,
        positions,
        order,
        pending,
        opened: now,
        last_beat: now,
        last_auth: now,
        reauth: Duration::from_secs(state.inner.cfg.realtime_reauth_secs),
        done: false,
    };
    let names: HashSet<String> = conn.live.iter().map(|t| t.name.clone()).collect();
    for f in replayed.iter().filter(|f| names.contains(&f.topic)) {
        conn.push(f);
    }
    let stream = futures_util::stream::unfold(conn, Conn::next);
    Ok(sse_response(Body::from_stream(stream)))
}

fn sse_response(body: Body) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-cache"),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        body,
    )
        .into_response()
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new().routes(routes!(sse))
}
