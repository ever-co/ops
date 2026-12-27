// SPDX-License-Identifier: Apache-2.0
//! `ever-now-fake` over HTTP: Ever Now's **seller-workspace API**, plus the **seller console** a provider uses to set
//! prices (a stand-in: Ever Now's console is a UI, here a few `/_console` routes), signed webhooks
//! (`{id, type, timestamp, data}`, Standard Webhooks) and a public profile read.
//!
//! What it models (testing-strategy §9 `evernow-fake`): workspace credentials (`ever_now_ws_…`, scopes),
//! workspace-owned accounts with one handle each (idempotent on `(workspace, handle)`; `handle_taken`,
//! `seller_kind_mismatch`, `idempotency_mismatch`), profiles with versions and `If-Match`, the
//! rule "`managed_by = ever-ops` needs `ever_ops_link`", pause / deactivate,
//! the listing (Ever Now is its master; the console changes it and emits `listing.updated`), webhook
//! endpoints with their secret answered once, the event replay, and a **write log** naming every write's
//! route and source so a test can prove what Ever Ops did and did not write (no listing write from Ever
//! Ops: no price leaves Ever Ops).
//!
//! A test double written from Ever Now's specs.

#![allow(
    clippy::many_single_char_names,
    reason = "a test double: `s` state, `h` headers, `n` the locked store, `a` an account"
)]

mod sales;

pub use sales::{ContactView, PayoutLine, PayoutView, ReportView, SlotView, SlotWindow};

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use ever_ops_evernow_api::{
    Account, AccountPatch, BlockDiscount, Envelope, Listing, ListingUpdated, MANAGED_BY,
    NewAccount, NewWebhook, Payee, Profile, StoredProfile, TrialSlot, Webhook, Workspace, webhook,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Handles nobody may claim (a stand-in for Ever Now's reserved-slug lists).
pub const RESERVED_HANDLES: [&str; 7] = ["admin", "api", "www", "help", "support", "now", "m"];

/// The scopes a credential can carry (Ever Now's closed list).
pub const SCOPES: [&str; 9] = [
    "accounts.write",
    "listing.write",
    "availability.write",
    "webhooks.write",
    "events.read",
    "payouts.route",
    "payouts.read",
    "usage.write",
    "trial.decide",
];

/// One write the fake accepted (the proof of who wrote what).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteLog {
    /// `workspace_api` | `console`.
    pub source: String,
    /// `POST /accounts`, `PUT /accounts/{id}/profile`, `PATCH /accounts/{id}`, `PUT /accounts/{id}/listing` …
    pub route: String,
    /// The account's handle, if any.
    pub handle: Option<String>,
    /// The fields written.
    pub fields: Vec<String>,
}

/// One webhook delivery attempt's outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    /// Event id.
    pub event_id: String,
    /// Event type.
    pub kind: String,
    /// Endpoint URL.
    pub url: String,
    /// Answer status (0 = transport failure).
    pub status: u16,
    /// Attempts made.
    pub attempts: u32,
}

#[derive(Debug, Clone)]
struct Hook {
    id: String,
    url: String,
    secret: String,
    event_types: Vec<String>,
    /// Disabled endpoints stay listed and hear nothing (Ever Now never deletes one).
    disabled: bool,
}

#[derive(Debug, Clone)]
struct Ws {
    id: String,
    name: String,
    payees: Vec<Payee>,
    hooks: Vec<Hook>,
    events: Vec<Envelope>,
    /// Bodies only the replay holds, that are no envelope (a test's stand-in for an event Ever Now itself
    /// cannot serialise any more): each carries an `id`, nothing else is promised.
    stray: Vec<Value>,
}

#[derive(Debug, Clone)]
struct Acct {
    id: String,
    workspace: String,
    handle: String,
    kind: String,
    display_name: String,
    paused: bool,
    deactivated: bool,
    payee: Option<String>,
    idempotency_key: String,
    profile: Option<Profile>,
    profile_version: u64,
    profile_source: String,
    listing: Listing,
}

#[derive(Debug, Default)]
struct Now {
    workspaces: BTreeMap<String, Ws>,
    credentials: HashMap<String, (String, Vec<String>)>,
    accounts: BTreeMap<String, Acct>,
    /// handle → account id, or `""` for a handle held outside every workspace.
    handles: BTreeMap<String, String>,
    next: u64,
    log: Vec<WriteLog>,
    deliveries: Vec<Delivery>,
    /// Sold slots (purchases), with their pools and unpaid settlement lines.
    slots: sales::Slots,
    /// Payouts made.
    payouts: Vec<PayoutView>,
}

impl Now {
    fn id(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("{prefix}_{:08}", self.next)
    }
}

/// The fake's shared state.
#[derive(Clone)]
pub struct FakeEverNow {
    now: Arc<Mutex<Now>>,
    http: reqwest::Client,
    public_url: String,
    /// Answer accounts' `profile_url` in the older form without `@`, `<origin>/<handle>` (an older Ever Now).
    bare_profile_urls: Arc<AtomicBool>,
}

impl std::fmt::Debug for FakeEverNow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeEverNow")
            .field("public_url", &self.public_url)
            .finish_non_exhaustive()
    }
}

/// A problem answer (`application/problem+json`).
#[derive(Debug)]
pub struct Problem {
    status: StatusCode,
    code: &'static str,
    detail: String,
}

impl Problem {
    fn new(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code,
            detail: detail.into(),
        }
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let body = json!({
            "type": format!("https://now.ever.co/problems/{}", self.code),
            "title": self.code, "status": self.status.as_u16(), "code": self.code, "detail": self.detail,
        });
        (
            self.status,
            [("content-type", "application/problem+json")],
            body.to_string(),
        )
            .into_response()
    }
}

type Answer<T> = Result<T, Problem>;

fn rfc3339_now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// Unix seconds: the envelope's `timestamp`, as Ever Now writes it.
fn unix_now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

fn random_token(prefix: &str) -> String {
    use rand::RngCore as _;
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    format!("{prefix}{}", hex::encode(b))
}

fn handle_ok(h: &str) -> bool {
    let b = h.as_bytes();
    (2..=63).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

impl FakeEverNow {
    /// An empty Ever Now; `public_url` is the origin profile URLs (`<origin>/@<handle>`) are built
    /// from (`https://now.ever.co`, or the fake's own address).
    #[must_use]
    pub fn new(public_url: &str) -> Self {
        Self {
            now: Arc::new(Mutex::new(Now::default())),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap_or_default(),
            public_url: public_url.trim_end_matches('/').to_owned(),
            bare_profile_urls: Arc::new(AtomicBool::new(false)),
        }
    }

    /// From now on, answer accounts' `profile_url` as `<origin>/<handle>`, without the `@` (what an
    /// older Ever Now answers), or again as `<origin>/@<handle>`.
    pub fn answer_bare_profile_urls(&self, bare: bool) {
        self.bare_profile_urls.store(bare, Ordering::Relaxed);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Now> {
        self.now
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Opens a workspace (the console's "create workspace" + "mint credential"); returns
    /// `(workspace id, credential)`. `payee_kind`: `seller_of_record` (hosted Ever Ops) or `own`.
    pub fn open_workspace(
        &self,
        name: &str,
        payee_kind: &str,
        scopes: &[&str],
    ) -> (String, String) {
        let mut n = self.lock();
        let id = n.id("ws");
        let payee = n.id("payee");
        n.workspaces.insert(
            id.clone(),
            Ws {
                id: id.clone(),
                name: name.to_owned(),
                payees: vec![Payee {
                    id: payee,
                    label: if payee_kind == "own" {
                        name.to_owned()
                    } else {
                        "Ever Ops (seller of record)".to_owned()
                    },
                    kind: payee_kind.to_owned(),
                    kyc: "verified".to_owned(),
                }],
                hooks: Vec::new(),
                events: Vec::new(),
                stray: Vec::new(),
            },
        );
        let token = random_token("ever_now_ws_");
        n.credentials.insert(
            token.clone(),
            (id.clone(), scopes.iter().map(|s| (*s).to_owned()).collect()),
        );
        (id, token)
    }

    /// Marks a handle as held outside every workspace (a personal seller already claimed it).
    pub fn hold_handle(&self, handle: &str) {
        self.lock().handles.insert(handle.to_owned(), String::new());
    }

    /// Renames an account's handle, as a seller does in Ever Now's console: the same account (same id) answers
    /// the new handle from now on, and its public profile is found under it. `false` when no account holds
    /// `old`, or `new` is taken.
    pub fn rename_handle(&self, old: &str, new: &str) -> bool {
        let mut n = self.lock();
        if n.handles.contains_key(new) {
            return false;
        }
        let Some(id) = n.handles.get(old).filter(|id| !id.is_empty()).cloned() else {
            return false;
        };
        let Some(account) = n.accounts.get_mut(&id) else {
            return false;
        };
        new.clone_into(&mut account.handle);
        n.handles.remove(old);
        n.handles.insert(new.to_owned(), id);
        true
    }

    /// Puts a body that is no readable envelope into the workspace's replay (never delivered): it gets the next
    /// event id, which is answered. What a consumer of `GET …/events` must survive.
    pub fn stray_event(&self, workspace: &str, mut body: Value) -> Option<String> {
        let mut n = self.lock();
        let id = n.id("evt");
        body["id"] = json!(id);
        n.workspaces.get_mut(workspace)?.stray.push(body);
        Some(id)
    }

    /// Every write accepted so far.
    #[must_use]
    pub fn write_log(&self) -> Vec<WriteLog> {
        self.lock().log.clone()
    }

    /// Every webhook delivery so far.
    #[must_use]
    pub fn deliveries(&self) -> Vec<Delivery> {
        self.lock().deliveries.clone()
    }

    /// The public profile of a handle (what a buyer sees), if listed and not deactivated.
    #[must_use]
    pub fn public_profile(&self, handle: &str) -> Option<Value> {
        let n = self.lock();
        let id = n.handles.get(handle)?;
        let a = n.accounts.get(id)?;
        if a.deactivated {
            return None;
        }
        Some(public_json(a, &self.public_url))
    }

    fn auth(&self, headers: &HeaderMap, scope: Option<&str>) -> Answer<(String, Vec<String>)> {
        let token = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or_else(|| {
                Problem::new(
                    StatusCode::UNAUTHORIZED,
                    "unauthenticated",
                    "a workspace credential is required",
                )
            })?;
        let n = self.lock();
        let (ws, scopes) = n.credentials.get(token).cloned().ok_or_else(|| {
            Problem::new(
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "unknown or revoked credential",
            )
        })?;
        if let Some(s) = scope
            && !scopes.iter().any(|x| x == s)
        {
            return Err(Problem::new(
                StatusCode::FORBIDDEN,
                "missing_scope",
                format!("this route needs `{s}`"),
            ));
        }
        Ok((ws, scopes))
    }

    fn account_of(n: &Now, ws: &str, id: &str) -> Answer<Acct> {
        n.accounts
            .get(id)
            .filter(|a| a.workspace == ws)
            .cloned()
            .ok_or_else(|| {
                Problem::new(
                    StatusCode::NOT_FOUND,
                    "not_found",
                    "no such account in this workspace",
                )
            })
    }

    fn account_dto(&self, a: &Acct) -> Account {
        Account {
            id: a.id.clone(),
            handle: a.handle.clone(),
            kind: a.kind.clone(),
            display_name: a.display_name.clone(),
            paused: a.paused,
            deactivated: a.deactivated,
            payee: a.payee.clone(),
            profile_version: a.profile_version,
            listing_version: a.listing.version,
            profile_url: if self.bare_profile_urls.load(Ordering::Relaxed) {
                format!("{}/{}", self.public_url, a.handle)
            } else {
                format!("{}/@{}", self.public_url, a.handle)
            },
        }
    }

    /// Changes a listing (console or API), bumps its version and emits `listing.updated` (one
    /// event per committed change, the full listing as held).
    fn change_listing(
        &self,
        id: &str,
        source: &str,
        changed: Vec<String>,
        apply: impl FnOnce(&mut Listing),
    ) -> Answer<Listing> {
        let (event, hooks) = {
            let mut n = self.lock();
            let event_id = n.id("evt");
            let a = n.accounts.get_mut(id).ok_or_else(|| {
                Problem::new(StatusCode::NOT_FOUND, "not_found", "no such account")
            })?;
            let before = a.listing.clone();
            apply(&mut a.listing);
            if a.listing == before {
                return Ok(before);
            }
            a.listing.version = before.version + 1;
            source.clone_into(&mut a.listing.source);
            a.listing.updated_at = rfc3339_now();
            a.paused = a.listing.paused;
            let data = ListingUpdated {
                schema_version: 1,
                seller: a.id.clone(),
                seller_handle: a.handle.clone(),
                workspace_id: Some(a.workspace.clone()),
                listing: a.listing.clone(),
                changed,
                source: source.to_owned(),
                version: a.listing.version,
                updated_at: a.listing.updated_at.clone(),
            };
            let ws = a.workspace.clone();
            let event = Envelope {
                id: event_id,
                kind: "listing.updated".to_owned(),
                timestamp: unix_now(),
                data: serde_json::to_value(&data).unwrap_or_default(),
            };
            let w = n
                .workspaces
                .get_mut(&ws)
                .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "workspace"))?;
            w.events.push(event.clone());
            let hooks: Vec<Hook> = w
                .hooks
                .iter()
                .filter(|h| !h.disabled)
                .filter(|h| {
                    h.event_types.is_empty() || h.event_types.iter().any(|t| t == "listing.updated")
                })
                .cloned()
                .collect();
            (event, hooks)
        };
        let listing: Listing =
            serde_json::from_value(event.data["listing"].clone()).unwrap_or_default();
        for hook in hooks {
            let this = self.clone();
            let event = event.clone();
            tokio::spawn(async move { this.deliver(hook, event).await });
        }
        Ok(listing)
    }

    /// Delivers one event to one endpoint: Standard Webhooks headers, three attempts (0 s, 1 s, 2 s). As on Ever
    /// Now, `webhook-id` is the **delivery's** id (one per endpoint); the body's `id` is the event's.
    async fn deliver(&self, hook: Hook, event: Envelope) {
        let body = serde_json::to_vec(&event).unwrap_or_default();
        let delivery_id = format!("dlv_{}_{}", hook.id, event.id);
        let mut status = 0u16;
        let mut attempts = 0u32;
        for wait in [0u64, 1, 2] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            attempts += 1;
            let ts = time::OffsetDateTime::now_utc().unix_timestamp();
            let Ok(sig) = webhook::sign(&hook.secret, &delivery_id, ts, &body) else {
                break;
            };
            let res = self
                .http
                .post(&hook.url)
                .header("content-type", "application/json")
                .header("webhook-id", &delivery_id)
                .header("webhook-timestamp", ts.to_string())
                .header("webhook-signature", sig)
                .body(body.clone())
                .send()
                .await;
            status = res.as_ref().map_or(0, |r| r.status().as_u16());
            if (200..300).contains(&status) {
                break;
            }
        }
        self.lock().deliveries.push(Delivery {
            event_id: event.id,
            kind: event.kind,
            url: hook.url,
            status,
            attempts,
        });
    }

    /// The router: Ever Now's `/v1/seller-workspace`, the console stand-in `/_console`, and the
    /// public profile read `/v1/public/profiles/{handle}`.
    pub fn router(&self) -> axum::Router {
        axum::Router::new()
            .route("/v1/seller-workspace", get(workspace))
            .route(
                "/v1/seller-workspace/accounts",
                get(list_accounts).post(create_account),
            )
            .route(
                "/v1/seller-workspace/accounts/{id}",
                get(get_account).patch(patch_account),
            )
            .route(
                "/v1/seller-workspace/accounts/{id}/profile",
                get(get_profile).put(put_profile),
            )
            .route(
                "/v1/seller-workspace/accounts/{id}/listing",
                get(get_listing).put(put_listing),
            )
            .route(
                "/v1/seller-workspace/webhooks",
                get(list_webhooks).post(create_webhook),
            )
            .route(
                "/v1/seller-workspace/webhooks/{id}/disable",
                post(disable_webhook),
            )
            .route("/v1/seller-workspace/events", get(events))
            .route(
                "/v1/seller-workspace/usage-reports",
                post(sales::usage_report),
            )
            .route("/v1/seller-workspace/slots", get(sales::slots))
            .route("/v1/seller-workspace/slots/{id}", get(sales::slot))
            .route("/v1/seller-workspace/payouts", get(sales::payouts))
            .route("/_console/purchases", post(sales::console_purchase))
            .route("/_console/slots/{id}/{step}", post(sales::console_slot))
            .route("/_console/payouts", post(sales::console_payout))
            .route("/v1/public/profiles/{handle}", get(public_profile))
            .route("/console", get(console_home))
            .route("/console/accounts/{handle}", get(console_page))
            .route("/_console/workspaces", post(console_workspace))
            .route("/_console/accounts/{handle}/listing", put(console_listing))
            .route("/_console/log", get(console_log))
            .route("/_console/deliveries", get(console_deliveries))
            .route("/_console/handles/{handle}/hold", post(console_hold))
            .route("/healthz", get(|| async { "ok" }))
            .with_state(self.clone())
    }
}

fn public_json(a: &Acct, public_url: &str) -> Value {
    let p = a.profile.clone().unwrap_or_default();
    let mut badges = vec![a.kind.clone()];
    if p.managed_by.as_deref() == Some(MANAGED_BY) {
        match (a.kind.as_str(), p.automated) {
            ("agent", Some(true)) => badges.push("automated".to_owned()),
            ("agent", _) => badges.push("m".to_owned()),
            ("team", _) if p.members.iter().any(|m| m.operated == Some(true)) => {
                badges.push("m".to_owned());
            }
            _ => {}
        }
    }
    json!({
        "handle": a.handle, "kind": a.kind, "url": format!("{public_url}/@{}", a.handle),
        "display_name": p.display_name, "tagline": p.tagline, "bio": p.bio, "tags": p.tags, "badges": badges,
        "operated_by": p.operated_by, "skills": p.skills, "experience_summary": p.experience_summary,
        "track_record": p.track_record, "members": p.members, "model_info": p.model_info, "autonomy": p.autonomy,
        "paused": a.paused, "listing": a.listing, "profile_version": a.profile_version,
    })
}

async fn workspace(State(s): State<FakeEverNow>, h: HeaderMap) -> Answer<Json<Workspace>> {
    let (ws, scopes) = s.auth(&h, None)?;
    let n = s.lock();
    let w = n
        .workspaces
        .get(&ws)
        .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "workspace"))?;
    let accounts = u32::try_from(n.accounts.values().filter(|a| a.workspace == ws).count())
        .unwrap_or(u32::MAX);
    Ok(Json(Workspace {
        id: w.id.clone(),
        name: w.name.clone(),
        accounts,
        payees: w.payees.clone(),
        scopes,
    }))
}

#[derive(Serialize)]
struct Items<T> {
    items: Vec<T>,
}

#[derive(Deserialize)]
struct AccountsPage {
    limit: Option<usize>,
    cursor: Option<String>,
}

/// The fake never answers more accounts than this per page, whatever `limit` asks: a caller that does not
/// follow `next_cursor` sees a short list in its tests, not only on a large workspace.
const ACCOUNTS_PAGE: usize = 2;

/// `GET /v1/seller-workspace/accounts?limit&cursor`: the workspace's accounts by id, a page at a time, with
/// `next_cursor` while more follow (as on Ever Now).
async fn list_accounts(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Query(q): Query<AccountsPage>,
) -> Answer<Json<Value>> {
    let (ws, _) = s.auth(&h, None)?;
    let n = s.lock();
    let size = q.limit.unwrap_or(ACCOUNTS_PAGE).clamp(1, ACCOUNTS_PAGE);
    let mut rest = n
        .accounts
        .values()
        .filter(|a| a.workspace == ws)
        .filter(|a| q.cursor.as_deref().is_none_or(|c| a.id.as_str() > c));
    let page: Vec<&Acct> = rest.by_ref().take(size).collect();
    let next_cursor = rest.next().and(page.last()).map(|a| a.id.clone());
    Ok(Json(json!({
        "items": page.iter().map(|a| s.account_dto(a)).collect::<Vec<_>>(),
        "next_cursor": next_cursor,
    })))
}

fn body<T: serde::de::DeserializeOwned>(raw: &[u8]) -> Answer<T> {
    serde_json::from_slice(raw).map_err(|e| {
        Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            e.to_string(),
        )
    })
}

#[allow(clippy::too_many_lines, reason = "Ever Now's create rules in order")]
async fn create_account(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    raw: axum::body::Bytes,
) -> Answer<Response> {
    let (ws, _) = s.auth(&h, Some("accounts.write"))?;
    let a: NewAccount = body(&raw)?;
    if !["human", "agent", "team"].contains(&a.kind.as_str()) {
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            "kind is human, agent or team",
        ));
    }
    if !handle_ok(&a.handle) || RESERVED_HANDLES.contains(&a.handle.as_str()) {
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "handle_invalid",
            "that handle cannot be claimed",
        ));
    }
    let mut n = s.lock();
    if let Some(prev) = n
        .accounts
        .values()
        .find(|x| x.workspace == ws && x.idempotency_key == a.idempotency_key)
        && prev.handle != a.handle
    {
        return Err(Problem::new(
            StatusCode::CONFLICT,
            "idempotency_mismatch",
            "this idempotency key named another handle",
        ));
    }
    match n.handles.get(&a.handle).cloned() {
        Some(id) if id.is_empty() => {
            return Err(Problem::new(
                StatusCode::CONFLICT,
                "handle_taken",
                "the handle is taken",
            ));
        }
        Some(id) => {
            let existing = n
                .accounts
                .get(&id)
                .cloned()
                .ok_or_else(|| Problem::new(StatusCode::CONFLICT, "handle_taken", "taken"))?;
            if existing.workspace != ws {
                return Err(Problem::new(
                    StatusCode::CONFLICT,
                    "handle_taken",
                    "the handle is taken",
                ));
            }
            if existing.kind != a.kind {
                return Err(Problem::new(
                    StatusCode::CONFLICT,
                    "seller_kind_mismatch",
                    "the kind is write-once",
                ));
            }
            if existing.display_name != a.display_name
                && let Some(x) = n.accounts.get_mut(&id)
            {
                x.display_name.clone_from(&a.display_name);
            }
            let dto = n
                .accounts
                .get(&id)
                .map(|x| s.account_dto(x))
                .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "account"))?;
            return Ok((StatusCode::OK, Json(dto)).into_response());
        }
        None => {}
    }
    let id = n.id("acct");
    let payee = n
        .workspaces
        .get(&ws)
        .and_then(|w| w.payees.first())
        .map(|p| p.id.clone());
    let acct = Acct {
        id: id.clone(),
        workspace: ws,
        handle: a.handle.clone(),
        kind: a.kind.clone(),
        display_name: a.display_name.clone(),
        paused: false,
        deactivated: false,
        payee,
        idempotency_key: a.idempotency_key,
        profile: None,
        profile_version: 0,
        profile_source: "workspace_api".to_owned(),
        listing: Listing {
            version: 1,
            source: "engine".to_owned(),
            updated_at: rfc3339_now(),
            currency: "USD".to_owned(),
            concurrency: Some(1),
            ..Listing::default()
        },
    };
    n.handles.insert(a.handle.clone(), id.clone());
    n.log.push(WriteLog {
        source: "workspace_api".to_owned(),
        route: "POST /accounts".to_owned(),
        handle: Some(a.handle),
        fields: vec!["handle".into(), "kind".into(), "display_name".into()],
    });
    let dto = s.account_dto(&acct);
    n.accounts.insert(id, acct);
    Ok((StatusCode::CREATED, Json(dto)).into_response())
}

async fn get_account(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Answer<Json<Account>> {
    let (ws, _) = s.auth(&h, None)?;
    let n = s.lock();
    Ok(Json(s.account_dto(&FakeEverNow::account_of(&n, &ws, &id)?)))
}

async fn patch_account(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: axum::body::Bytes,
) -> Answer<Json<Account>> {
    let (ws, _) = s.auth(&h, Some("accounts.write"))?;
    let p: AccountPatch = body(&raw)?;
    let handle = {
        let mut n = s.lock();
        let a = FakeEverNow::account_of(&n, &ws, &id)?;
        if let Some(d) = p.deactivated
            && let Some(x) = n.accounts.get_mut(&id)
        {
            x.deactivated = d;
        }
        let mut fields = Vec::new();
        if p.paused.is_some() {
            fields.push("paused".to_owned());
        }
        if p.deactivated.is_some() {
            fields.push("deactivated".to_owned());
        }
        n.log.push(WriteLog {
            source: "workspace_api".to_owned(),
            route: "PATCH /accounts/{id}".to_owned(),
            handle: Some(a.handle.clone()),
            fields,
        });
        a.handle
    };
    if let Some(paused) = p.paused {
        // the listing pauses exactly as the console's pause does
        s.change_listing(&id, "workspace_api", vec!["paused".to_owned()], |l| {
            l.paused = paused;
        })?;
    }
    let _ = handle;
    let n = s.lock();
    Ok(Json(s.account_dto(&FakeEverNow::account_of(&n, &ws, &id)?)))
}

async fn get_profile(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Answer<Json<StoredProfile>> {
    let (ws, _) = s.auth(&h, None)?;
    let n = s.lock();
    let a = FakeEverNow::account_of(&n, &ws, &id)?;
    Ok(Json(StoredProfile {
        version: a.profile_version,
        source: a.profile_source,
        profile: a.profile.unwrap_or_default(),
    }))
}

/// Ever Now's input rules for a profile.
fn check_profile(kind: &str, p: &Profile) -> Answer<()> {
    let bad = |m: &str| {
        Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            m.to_owned(),
        ))
    };
    if p.managed_by.as_deref().is_some_and(|m| m != MANAGED_BY) {
        return bad("managed_by is ever-ops or absent");
    }
    if p.managed_by.is_some() && p.ever_ops_link.is_none() {
        return bad("managed_by = ever-ops needs ever_ops_link");
    }
    if let Some(l) = &p.ever_ops_link
        && (!(l.instance_url.starts_with("https://")
            || l.instance_url.starts_with("http://127.0.0.1")
            || l.instance_url.starts_with("http://localhost"))
            || !["agent", "team", "human"].contains(&l.kind.as_str()))
    {
        return bad("ever_ops_link: an https instance_url and kind agent | team | human");
    }
    if p.autonomy
        .as_deref()
        .is_some_and(|a| !["supervised", "autonomous"].contains(&a))
    {
        return bad("autonomy is supervised or autonomous");
    }
    if p.model_info
        .as_ref()
        .is_some_and(|m| m.chars().count() > 120)
        || p.experience_summary
            .as_ref()
            .is_some_and(|m| m.chars().count() > 500)
        || p.skills.len() > 20
        || p.skills.iter().any(|s| s.chars().count() > 40)
        || p.track_record.len() > 20
        || p.bio.chars().count() > 1000
        || p.tagline.as_ref().is_some_and(|t| t.chars().count() > 80)
    {
        return bad("a profile field is over its cap");
    }
    if !p.members.is_empty() && kind != "team" {
        return bad("only a team has a member list");
    }
    if p.members.len() > 25 {
        return bad("at most 25 members");
    }
    Ok(())
}

async fn put_profile(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: axum::body::Bytes,
) -> Answer<Json<StoredProfile>> {
    let (ws, _) = s.auth(&h, Some("listing.write"))?;
    let p: Profile = body(&raw)?;
    let mut n = s.lock();
    let a = FakeEverNow::account_of(&n, &ws, &id)?;
    check_profile(&a.kind, &p)?;
    if let Some(v) = h.get("if-match").and_then(|v| v.to_str().ok())
        && v.trim_matches('"') != a.profile_version.to_string()
    {
        return Err(Problem::new(
            StatusCode::PRECONDITION_FAILED,
            "version_mismatch",
            format!("the profile is at version {}", a.profile_version),
        ));
    }
    let x = n
        .accounts
        .get_mut(&id)
        .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "account"))?;
    if x.profile.as_ref() != Some(&p) {
        x.profile_version += 1;
        "workspace_api".clone_into(&mut x.profile_source);
        x.display_name.clone_from(&p.display_name);
        x.profile = Some(p.clone());
        let fields = serde_json::to_value(&p)
            .ok()
            .and_then(|v| v.as_object().map(|o| o.keys().cloned().collect()))
            .unwrap_or_default();
        let handle = x.handle.clone();
        n.log.push(WriteLog {
            source: "workspace_api".to_owned(),
            route: "PUT /accounts/{id}/profile".to_owned(),
            handle: Some(handle),
            fields,
        });
    }
    let x = n
        .accounts
        .get(&id)
        .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "account"))?;
    Ok(Json(StoredProfile {
        version: x.profile_version,
        source: x.profile_source.clone(),
        profile: p,
    }))
}

async fn get_listing(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Answer<Json<Listing>> {
    let (ws, _) = s.auth(&h, None)?;
    let n = s.lock();
    Ok(Json(FakeEverNow::account_of(&n, &ws, &id)?.listing))
}

/// The listing as the console (or a workspace credential with `listing.write`) sets it — Ever Now's
/// commerce attributes. Every field optional: the given ones are merged.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListingInput {
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    price_minor: Option<i64>,
    #[serde(default)]
    block_discounts: Option<Vec<BlockDiscount>>,
    #[serde(default)]
    billing_mode: Option<String>,
    #[serde(default)]
    team_rate_minor: Option<i64>,
    #[serde(default)]
    member_rates: Option<BTreeMap<String, i64>>,
    #[serde(default)]
    trial: Option<TrialSlot>,
    #[serde(default)]
    next_slot_at: Option<String>,
    #[serde(default)]
    concurrency: Option<u32>,
    #[serde(default)]
    paused: Option<bool>,
}

fn apply_listing(input: ListingInput) -> (Vec<String>, impl FnOnce(&mut Listing)) {
    let mut changed = Vec::new();
    for (name, set) in [
        ("currency", input.currency.is_some()),
        ("price_minor", input.price_minor.is_some()),
        ("block_discounts", input.block_discounts.is_some()),
        ("billing_mode", input.billing_mode.is_some()),
        ("team_rate_minor", input.team_rate_minor.is_some()),
        ("member_rates", input.member_rates.is_some()),
        ("trial", input.trial.is_some()),
        ("next_slot_at", input.next_slot_at.is_some()),
        ("concurrency", input.concurrency.is_some()),
        ("paused", input.paused.is_some()),
    ] {
        if set {
            changed.push(name.to_owned());
        }
    }
    (changed, move |l: &mut Listing| {
        if let Some(v) = input.currency {
            l.currency = v;
        }
        if let Some(v) = input.price_minor {
            l.price_minor = Some(v);
        }
        if let Some(v) = input.block_discounts {
            l.block_discounts = v;
        }
        if let Some(v) = input.billing_mode {
            l.billing_mode = Some(v);
        }
        if let Some(v) = input.team_rate_minor {
            l.team_rate_minor = Some(v);
        }
        if let Some(v) = input.member_rates {
            l.member_rates = v;
        }
        if let Some(v) = input.trial {
            l.trial = Some(v);
        }
        if let Some(v) = input.next_slot_at {
            l.next_slot_at = Some(v);
        }
        if let Some(v) = input.concurrency {
            l.concurrency = Some(v);
        }
        if let Some(v) = input.paused {
            l.paused = v;
        }
    })
}

async fn put_listing(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: axum::body::Bytes,
) -> Answer<Json<Listing>> {
    let (ws, _) = s.auth(&h, Some("listing.write"))?;
    let input: ListingInput = body(&raw)?;
    let handle = {
        let n = s.lock();
        FakeEverNow::account_of(&n, &ws, &id)?.handle
    };
    let (changed, apply) = apply_listing(input);
    s.lock().log.push(WriteLog {
        source: "workspace_api".to_owned(),
        route: "PUT /accounts/{id}/listing".to_owned(),
        handle: Some(handle),
        fields: changed.clone(),
    });
    Ok(Json(s.change_listing(
        &id,
        "workspace_api",
        changed,
        apply,
    )?))
}

/// `GET /v1/seller-workspace/webhooks` (`webhooks.write`): `{endpoints: [{id, url, event_types, disabled_at}]}`,
/// newest first, disabled ones listed, never a secret (Ever Now's shape).
async fn list_webhooks(State(s): State<FakeEverNow>, h: HeaderMap) -> Answer<Json<Value>> {
    let (ws, _) = s.auth(&h, Some("webhooks.write"))?;
    let n = s.lock();
    let w = n
        .workspaces
        .get(&ws)
        .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "workspace"))?;
    let endpoints: Vec<Value> = w
        .hooks
        .iter()
        .rev()
        .map(|x| {
            json!({
                "id": x.id,
                "url": x.url,
                "event_types": x.event_types,
                "disabled_at": x.disabled.then_some("2026-12-08T00:00:00Z"),
            })
        })
        .collect();
    Ok(Json(json!({ "endpoints": endpoints })))
}

async fn create_webhook(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    raw: axum::body::Bytes,
) -> Answer<Response> {
    let (ws, _) = s.auth(&h, Some("webhooks.write"))?;
    let new: NewWebhook = body(&raw)?;
    if !(new.url.starts_with("https://")
        || new.url.starts_with("http://127.0.0.1")
        || new.url.starts_with("http://localhost")
        || new.url.starts_with("http://host.docker.internal"))
    {
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            "an https URL (loopback http in tests)",
        ));
    }
    let secret = {
        use rand::RngCore as _;
        let mut b = [0u8; 32];
        rand::rng().fill_bytes(&mut b);
        webhook::new_secret(&b)
    };
    let mut n = s.lock();
    let id = n.id("wh");
    let w = n
        .workspaces
        .get_mut(&ws)
        .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "workspace"))?;
    // as on Ever Now: one live endpoint per URL in a workspace
    if w.hooks.iter().any(|x| x.url == new.url && !x.disabled) {
        return Err(Problem::new(
            StatusCode::CONFLICT,
            "endpoint_exists",
            "this URL is already a live endpoint of the workspace",
        ));
    }
    w.hooks.push(Hook {
        id: id.clone(),
        url: new.url.clone(),
        secret: secret.clone(),
        event_types: new.event_types,
        disabled: false,
    });
    n.log.push(WriteLog {
        source: "workspace_api".to_owned(),
        route: "POST /webhooks".to_owned(),
        handle: None,
        fields: vec!["url".into()],
    });
    Ok((
        StatusCode::CREATED,
        Json(Webhook {
            id,
            url: new.url,
            secret: Some(secret),
        }),
    )
        .into_response())
}

/// `POST /v1/seller-workspace/webhooks/{id}/disable` (`webhooks.write`): disabled, never deleted.
async fn disable_webhook(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    let (ws, _) = s.auth(&h, Some("webhooks.write"))?;
    let mut n = s.lock();
    let hook = n
        .workspaces
        .get_mut(&ws)
        // an endpoint that is already off answers like one that never was (as on Ever Now)
        .and_then(|w| w.hooks.iter_mut().find(|x| x.id == id && !x.disabled))
        .ok_or_else(|| {
            Problem::new(
                StatusCode::NOT_FOUND,
                "endpoint_not_found",
                "no such live endpoint in this workspace",
            )
        })?;
    hook.disabled = true;
    Ok(Json(json!({ "id": id, "disabled": true })))
}

#[derive(Deserialize)]
struct After {
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

/// `GET /v1/seller-workspace/events?after&limit` (`events.read` or `webhooks.write`): the replay, oldest first,
/// each item the body a delivery carries. `next_after` is the last id of the page, `null` on an empty page.
async fn events(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Query(q): Query<After>,
) -> Answer<Json<Value>> {
    let (ws, scopes) = s.auth(&h, None)?;
    if !scopes
        .iter()
        .any(|x| x == "events.read" || x == "webhooks.write")
    {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "missing_scope",
            "this route needs `events.read` or `webhooks.write`",
        ));
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let n = s.lock();
    let w = n
        .workspaces
        .get(&ws)
        .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "workspace"))?;
    // the events and the stray bodies, by id
    let mut all: Vec<(String, Value)> = w
        .events
        .iter()
        .map(|e| (e.id.clone(), serde_json::to_value(e).unwrap_or_default()))
        .chain(
            w.stray
                .iter()
                .map(|b| (b["id"].as_str().unwrap_or_default().to_owned(), b.clone())),
        )
        .filter(|(id, _)| q.after.as_ref().is_none_or(|a| id.as_str() > a.as_str()))
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all.truncate(limit);
    Ok(Json(json!({
        "next_after": all.last().map(|(id, _)| id.clone()),
        "events": all.into_iter().map(|(_, body)| body).collect::<Vec<_>>(),
        "limit": limit,
    })))
}

async fn public_profile(
    State(s): State<FakeEverNow>,
    Path(handle): Path<String>,
) -> Answer<Json<Value>> {
    s.public_profile(&handle)
        .map(Json)
        .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "no such profile"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenWorkspace {
    name: String,
    #[serde(default)]
    payee_kind: Option<String>,
    #[serde(default)]
    scopes: Option<Vec<String>>,
}

async fn console_workspace(
    State(s): State<FakeEverNow>,
    raw: axum::body::Bytes,
) -> Answer<Response> {
    let o: OpenWorkspace = body(&raw)?;
    let scopes: Vec<String> = o
        .scopes
        .unwrap_or_else(|| SCOPES.iter().map(|x| (*x).to_owned()).collect());
    if let Some(bad) = scopes.iter().find(|x| !SCOPES.contains(&x.as_str())) {
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            format!("unknown scope `{bad}`"),
        ));
    }
    let refs: Vec<&str> = scopes.iter().map(String::as_str).collect();
    let (id, credential) = s.open_workspace(
        &o.name,
        o.payee_kind.as_deref().unwrap_or("seller_of_record"),
        &refs,
    );
    Ok((
        StatusCode::CREATED,
        Json(json!({ "workspace_id": id, "credential": credential, "scopes": scopes })),
    )
        .into_response())
}

async fn console_listing(
    State(s): State<FakeEverNow>,
    Path(handle): Path<String>,
    raw: axum::body::Bytes,
) -> Answer<Json<Listing>> {
    let input: ListingInput = body(&raw)?;
    let id = {
        let n = s.lock();
        n.handles
            .get(&handle)
            .filter(|i| !i.is_empty())
            .cloned()
            .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "no such handle"))?
    };
    let (changed, apply) = apply_listing(input);
    s.lock().log.push(WriteLog {
        source: "console".to_owned(),
        route: "PUT /_console/accounts/{handle}/listing".to_owned(),
        handle: Some(handle),
        fields: changed.clone(),
    });
    Ok(Json(s.change_listing(&id, "console", changed, apply)?))
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn console_html(title: &str, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{t}</title></head><body>         <p><strong>ever-now-fake</strong>: a stand-in for Ever Now's seller console. Prices,          block discounts and availability are edited here, never in Ever Ops.</p><h1>{t}</h1>{body}</body></html>",
        t = escape_html(title)
    );
    (
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response()
}

/// The console's home: every account the fake holds (the "Edit in Ever Now" target before a profile is
/// listed).
async fn console_home(State(s): State<FakeEverNow>) -> Response {
    let mut rows = String::new();
    for a in s.lock().accounts.values().filter(|a| !a.deactivated) {
        let h = escape_html(&a.handle);
        let _ = write!(
            rows,
            "<li><a href=\"/console/accounts/{h}\">{h}</a> ({})</li>",
            escape_html(&a.kind)
        );
    }
    console_html("Seller console", &format!("<ul>{rows}</ul>"))
}

/// One account's console page (the "Edit in Ever Now" target of Ever Ops's provider portal): the listing as
/// Ever Now holds it. Tests change it through `PUT /_console/accounts/{handle}/listing`.
async fn console_page(State(s): State<FakeEverNow>, Path(handle): Path<String>) -> Response {
    let n = s.lock();
    let Some(a) = n
        .handles
        .get(&handle)
        .and_then(|id| n.accounts.get(id))
        .filter(|a| !a.deactivated)
    else {
        return (StatusCode::NOT_FOUND, "no such account").into_response();
    };
    let listing = serde_json::to_string_pretty(&a.listing).unwrap_or_default();
    console_html(
        &format!("Listing of {}", a.handle),
        &format!(
            "<p data-testid=\"console-account\">{} · {}</p><pre data-testid=\"console-listing\">{}</pre>",
            escape_html(&a.display_name),
            escape_html(&a.kind),
            escape_html(&listing)
        ),
    )
}

async fn console_log(State(s): State<FakeEverNow>) -> Json<Items<WriteLog>> {
    Json(Items {
        items: s.write_log(),
    })
}

async fn console_deliveries(State(s): State<FakeEverNow>) -> Json<Items<Delivery>> {
    Json(Items {
        items: s.deliveries(),
    })
}

async fn console_hold(State(s): State<FakeEverNow>, Path(handle): Path<String>) -> StatusCode {
    s.hold_handle(&handle);
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::FakeEverNow;

    type Res = Result<(), Box<dyn std::error::Error>>;

    /// Spec 031: a linked profile is `managed_by = ever-ops` with its `ever_ops_link`; another mark and
    /// a mark without its link are refused.
    #[tokio::test]
    async fn a_linked_profile_is_ever_ops_with_its_link() -> Res {
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", probe.local_addr()?);
        let fake = FakeEverNow::new(&url);
        let router = fake.router();
        tokio::spawn(async move {
            let _ = axum::serve(probe, router).await;
        });
        let http = reqwest::Client::new();
        let ws: Value = http
            .post(format!("{url}/_console/workspaces"))
            .json(&json!({ "name": "Rename test" }))
            .send()
            .await?
            .json()
            .await?;
        let bearer = format!("Bearer {}", ws["credential"].as_str().ok_or("credential")?);
        let account: Value = http
            .post(format!("{url}/v1/seller-workspace/accounts"))
            .header("authorization", &bearer)
            .json(&json!({ "handle": "jolt-rename", "kind": "agent", "display_name": "Jolt", "idempotency_key": "k1" }))
            .send()
            .await?
            .json()
            .await?;
        let profile_url = format!(
            "{url}/v1/seller-workspace/accounts/{}/profile",
            account["id"].as_str().ok_or("account id")?
        );
        let link = json!({ "instance_url": "https://ops-app.ever.co", "kind": "agent", "ref": "a1", "provider_ref": "p1" });
        let put = |body: Value| {
            http.put(&profile_url)
                .header("authorization", &bearer)
                .json(&body)
                .send()
        };

        let linked =
            put(json!({ "display_name": "Jolt", "managed_by": "ever-ops", "ever_ops_link": link }))
                .await?;
        assert_eq!(linked.status(), 200);
        let stored: Value = linked.json().await?;
        assert_eq!(stored["managed_by"], "ever-ops", "{stored}");
        assert_eq!(stored["ever_ops_link"], link, "{stored}");
        let public = fake.public_profile("jolt-rename").ok_or("public profile")?;
        assert_eq!(
            public["badges"],
            json!(["agent", "m"]),
            "the Operated badge (key m): {public}"
        );

        // refused: an unknown mark, a mark without its link
        for (what, body) in [
            (
                "unknown mark",
                json!({ "display_name": "J", "managed_by": "ever-n", "ever_ops_link": link }),
            ),
            (
                "no link",
                json!({ "display_name": "J", "managed_by": "ever-ops" }),
            ),
        ] {
            let r = put(body).await?;
            assert_eq!(r.status(), 422, "{what}");
        }
        Ok(())
    }

    /// One of Ever Now's own event schemas (copied under the contract crate's fixtures, with their source commit).
    fn real_schema(name: &str) -> Result<jsonschema::Validator, Box<dyn std::error::Error>> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/evernow/fixtures/events")
            .join(format!("{name}.schema.json"));
        let schema: Value = serde_json::from_slice(&std::fs::read(path)?)?;
        Ok(jsonschema::validator_for(&schema)?)
    }

    /// The fake cannot drift from the real thing: every sale event it emits validates against Ever Now's own
    /// JSON Schema, the replay serves them in Ever Now's shape, and the read-back names the buyer only once the
    /// payment was captured.
    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn sale_events_are_ever_nows_real_shapes() -> Res {
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", probe.local_addr()?);
        let fake = FakeEverNow::new(&url);
        let router = fake.router();
        tokio::spawn(async move {
            let _ = axum::serve(probe, router).await;
        });
        let http = reqwest::Client::new();
        let (ws, credential) = fake.open_workspace("Schemas", "seller_of_record", &super::SCOPES);
        let bearer = format!("Bearer {credential}");
        let account: Value = http
            .post(format!("{url}/v1/seller-workspace/accounts"))
            .header("authorization", &bearer)
            .json(&json!({ "handle": "jigsaw-squad", "kind": "team", "display_name": "Jigsaw Squad", "idempotency_key": "k" }))
            .send()
            .await?
            .json()
            .await?;
        let id = account["id"].as_str().ok_or("account id")?;
        let link = json!({ "instance_url": "https://ops-app.ever.co", "kind": "team", "ref": "t1", "provider_ref": "p1" });
        let put = http
            .put(format!("{url}/v1/seller-workspace/accounts/{id}/profile"))
            .header("authorization", &bearer)
            .json(&json!({ "display_name": "Jigsaw Squad", "managed_by": "ever-ops", "ever_ops_link": link,
                "members": [{ "display_name": "Jolt", "member_kind": "agent", "operated": true, "role": "engineer" }] }))
            .send()
            .await?;
        assert_eq!(put.status(), 200);
        let priced = http
            .put(format!("{url}/_console/accounts/jigsaw-squad/listing"))
            .json(&json!({ "price_minor": 8900, "currency": "USD" }))
            .send()
            .await?;
        assert!(priced.status().is_success());

        // an uncaptured sale: the buyer is an account id and nothing else
        let sold: Value = http
            .post(format!("{url}/_console/purchases"))
            .json(&json!({ "handle": "jigsaw-squad", "hours": 2, "buyer": "01BUYER", "buyer_handle": "acme",
                "buyer_email": "buyer@example.test", "engagement_ref": "ref-1", "capture": false }))
            .send()
            .await?
            .json()
            .await?;
        let slot = sold["slot_id"].as_str().ok_or("slot id")?.to_owned();
        let read = |slot: String| {
            let (http, url, bearer) = (http.clone(), url.clone(), bearer.clone());
            async move {
                http.get(format!("{url}/v1/seller-workspace/slots/{slot}"))
                    .header("authorization", &bearer)
                    .send()
                    .await?
                    .json::<Value>()
                    .await
            }
        };
        let before = read(slot.clone()).await?;
        assert!(
            before["buyer_contact"].is_null() && before["buyer_handle"].is_null(),
            "{before}"
        );
        for step in ["capture", "start", "end"] {
            let r = http
                .post(format!("{url}/_console/slots/{slot}/{step}"))
                .send()
                .await?;
            assert_eq!(r.status(), 200, "{step}");
        }
        let after = read(slot.clone()).await?;
        assert_eq!(
            after["buyer_contact"]["email"], "buyer@example.test",
            "{after}"
        );
        assert_eq!(after["buyer_handle"], "acme");
        assert_eq!(after["status"], "ended");
        // a second sale, cancelled before its start
        let second: Value = http
            .post(format!("{url}/_console/purchases"))
            .json(&json!({ "handle": "jigsaw-squad", "buyer": "01BUYER", "capture": false }))
            .send()
            .await?
            .json()
            .await?;
        let cancelled = http
            .post(format!(
                "{url}/_console/slots/{}/cancel",
                second["slot_id"].as_str().ok_or("slot id")?
            ))
            .json(&json!({ "why": "capture_declined" }))
            .send()
            .await?;
        assert_eq!(cancelled.status(), 200);

        // the replay: Ever Now's page shape, a cursor, unix timestamps
        let page: Value = http
            .get(format!("{url}/v1/seller-workspace/events?limit=3"))
            .header("authorization", &bearer)
            .send()
            .await?
            .json()
            .await?;
        let first = page["events"].as_array().ok_or("events")?;
        assert_eq!(
            (first.len(), page["limit"].as_u64()),
            (3, Some(3)),
            "{page}"
        );
        let cursor = page["next_after"].as_str().ok_or("next_after")?;
        assert_eq!(cursor, first[2]["id"].as_str().ok_or("id")?);
        let rest: Value = http
            .get(format!("{url}/v1/seller-workspace/events?after={cursor}"))
            .header("authorization", &bearer)
            .send()
            .await?
            .json()
            .await?;
        let mut all = first.clone();
        all.extend(rest["events"].as_array().ok_or("events")?.iter().cloned());
        let kinds: Vec<&str> = all.iter().filter_map(|e| e["type"].as_str()).collect();
        assert_eq!(
            kinds,
            [
                "listing.updated",
                "time.slot_won",
                "slot.contact_exchange_ready",
                "time.slot_started",
                "time.slot_ended",
                "time.slot_won",
                "time.slot_cancelled"
            ]
        );
        for event in &all {
            assert!(event["timestamp"].is_i64(), "unix seconds: {event}");
            let schema = match event["type"].as_str().ok_or("type")? {
                "time.slot_won" => "time.slot_won.v2",
                "time.slot_started" => "time.slot_started.v1",
                "time.slot_ended" => "time.slot_ended.v2",
                "time.slot_cancelled" => "time.slot_cancelled.v2",
                "slot.contact_exchange_ready" => "slot.contact_exchange_ready.v2",
                _ => continue,
            };
            let errors: Vec<String> = real_schema(schema)?
                .iter_errors(&event["data"])
                .map(|e| format!("{} at {}", e, e.instance_path()))
                .collect();
            assert!(errors.is_empty(), "{schema}: {errors:?}\n{event}");
        }
        // the sale itself names no buyer; the first purchase of a buyer is marked, the second is not
        let won = &all[1]["data"];
        assert!(
            won["buyer_handle"].is_null() && won.get("buyer_email").is_none(),
            "{won}"
        );
        assert_eq!(won["workspace_id"], ws.as_str());
        assert_eq!(won["seller"], "jigsaw-squad");
        assert_eq!(won["engagement_ref"], "ref-1");
        assert_eq!(won["ever_ops_link"], link);
        assert_eq!(won["members"][0]["kind"], "agent");
        assert_eq!(
            (&won["first_purchase"], &all[5]["data"]["first_purchase"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(all[2]["data"]["buyer_handle"], "acme");
        Ok(())
    }
}
