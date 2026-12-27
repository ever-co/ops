// SPDX-License-Identifier: Apache-2.0
//! An API under test: a migrated [`World`](crate::World), the `api` and `hooks` routers built
//! exactly as the server builds them (self-host mode, a test TOTP key, mail captured in memory),
//! and the [`Contract`] — every request a test sends goes through [`Api::send`], which validates
//! the answer against `/v1/openapi.json` and fails the test on any drift.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use ever_ops_api::{ApiConfig, ApiState};
use ever_ops_core::env::Env;
use ever_ops_core::roles::{Mode, Role};
use ever_ops_notifier_api::{Mail, MailSender, NotifyError};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt as _;
use uuid::Uuid;

use crate::World;
use crate::contract::Contract;

/// The TOTP sealing key the test instance runs with (test only).
pub const TEST_TOTP_KEY: &str = "0000000000000000000000000000000000000000000000000000000000000001";

/// Mail sent by the API, captured.
#[derive(Default)]
pub struct Outbox(pub Mutex<Vec<Mail>>);

#[async_trait]
impl MailSender for Outbox {
    fn provider(&self) -> &'static str {
        "test"
    }

    async fn send(&self, mail: &Mail) -> Result<(), NotifyError> {
        self.0
            .lock()
            .map_err(|e| NotifyError::Delivery(e.to_string()))?
            .push(mail.clone());
        Ok(())
    }
}

/// An answer.
#[derive(Debug, Clone)]
pub struct Answer {
    /// Status.
    pub status: StatusCode,
    /// Headers.
    pub headers: HeaderMap,
    /// The JSON body (`Null` when empty or not JSON).
    pub json: Value,
}

impl Answer {
    /// `code` of a problem answer.
    #[must_use]
    pub fn code(&self) -> &str {
        self.json["code"].as_str().unwrap_or_default()
    }
}

/// A request.
#[derive(Debug, Clone, Default)]
pub struct Req {
    /// Bearer token.
    pub bearer: Option<String>,
    /// Extra headers.
    pub headers: Vec<(String, String)>,
    /// JSON body.
    pub body: Option<Value>,
}

impl Req {
    /// With a bearer token.
    #[must_use]
    pub fn as_(bearer: &str) -> Self {
        Self {
            bearer: Some(bearer.to_owned()),
            ..Self::default()
        }
    }

    /// No credential.
    #[must_use]
    pub fn anonymous() -> Self {
        Self::default()
    }

    /// Adds a JSON body.
    #[must_use]
    pub fn json(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }

    /// Adds a header.
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Adds a fresh `Idempotency-Key`.
    #[must_use]
    pub fn idem(self) -> Self {
        let key = format!("test-{}", Uuid::now_v7().simple());
        self.header("idempotency-key", &key)
    }
}

/// The API under test.
pub struct Api {
    /// The world (database + seeded tenants).
    pub world: World,
    /// The `api` role's router.
    pub router: Router,
    /// The `hooks` role's router.
    pub hooks: Router,
    /// The `instance` role (serve it with `ever_ops_api::instance::serve_mtls` for real mTLS).
    pub instance: Router,
    /// The document and the coverage.
    pub contract: Contract,
    /// Captured mail.
    pub outbox: Arc<Outbox>,
    /// The system pool (`ever_ops_worker`) for fixtures.
    pub sys: PgPool,
}

fn env(pairs: &[(&str, &str)]) -> Env<HashMap<String, String>> {
    Env::from_source(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    )
}

/// Builds the API state for a database (`app_url` for the app pool; `sys_url` for the system pool).
pub async fn state_for(app_url: &str, sys_url: &str, outbox: Arc<Outbox>) -> Result<ApiState> {
    state_with(app_url, sys_url, outbox, &[]).await
}

fn base_env(extra: &[(&str, &str)]) -> Env<HashMap<String, String>> {
    let mut pairs = vec![
        ("EVER_OPS_MODE", "selfhost"),
        ("EVER_OPS_PUBLIC_URL", "http://localhost:3000"),
        ("EVER_OPS_TOTP_KEY", TEST_TOTP_KEY),
    ];
    pairs.extend_from_slice(extra);
    env(&pairs)
}

/// [`state_for`] with extra variables (`EVER_OPS_FLAGS`, `EVER_OPS_EVER_NOW_URL`, …).
pub async fn state_with(
    app_url: &str,
    sys_url: &str,
    outbox: Arc<Outbox>,
    extra: &[(&str, &str)],
) -> Result<ApiState> {
    let app = ever_ops_db::connect(app_url, 8, "test:app").await?;
    let sys = ever_ops_db::connect(sys_url, 8, "test:sys").await?;
    let e = base_env(extra);
    Ok(ApiState::new(
        app,
        sys,
        outbox,
        ever_ops_plugin_host::Host::from_env(&e, Mode::Selfhost)?,
        ApiConfig::from_env(&e)?,
        ever_ops_auth::issuers::from_env(&e)?,
        vec![Role::Api, Role::Hooks],
    )
    // the connector plugins the variables enable (`EVER_OPS_GW_<TOOL>_ENABLED`; none by default)
    .with_connectors(ever_ops_gateway::connectors_from_env(&e, Mode::Selfhost)?))
}

impl Api {
    /// A fresh world and API.
    pub async fn new() -> Result<Self> {
        Self::with_env(&[]).await
    }

    /// A fresh world and API with extra variables (`EVER_OPS_FLAGS`, …); the contract is the document
    /// this configuration serves.
    pub async fn with_env(extra: &[(&str, &str)]) -> Result<Self> {
        let world = crate::world().await?;
        let outbox = Arc::new(Outbox::default());
        let state = state_with(
            &world.db.app_url,
            &world.db.worker_url,
            outbox.clone(),
            extra,
        )
        .await?;
        let doc = {
            let e = base_env(extra);
            ever_ops_api::openapi_document(&ever_ops_plugin_host::Host::from_env(
                &e,
                Mode::Selfhost,
            )?)
        };
        let sys = ever_ops_db::connect(&world.db.worker_url, 4, "test:fixtures").await?;
        Ok(Self {
            router: ever_ops_api::api_router(state.clone()),
            hooks: ever_ops_api::hooks_router(state.clone()),
            instance: ever_ops_api::instance_router(state),
            contract: Contract::new(doc),
            outbox,
            sys,
            world,
        })
    }

    /// Sends a request to the role that serves `path` and checks the answer against the contract.
    pub async fn send(&self, method: Method, path: &str, req: Req) -> Result<Answer> {
        let mut builder = Request::builder().method(method.clone()).uri(path);
        if let Some(b) = &req.bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {b}"));
        }
        for (k, v) in &req.headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        let body = match &req.body {
            Some(json) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        let router = if path.starts_with("/v1/webhooks/") {
            &self.hooks
        } else {
            &self.router
        };
        let res = router.clone().oneshot(builder.body(body)?).await?;
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = axum::body::to_bytes(res.into_body(), 16 << 20).await?;
        let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if headers.get("x-request-id").is_none() {
            bail!("{method} {path}: no X-Request-Id on the answer");
        }
        self.contract
            .check(method.as_str(), path, status.as_u16(), content_type, &json)
            .map_err(|e| anyhow!("contract: {e}"))?;
        Ok(Answer {
            status,
            headers,
            json,
        })
    }

    /// `GET`.
    pub async fn get(&self, path: &str, req: Req) -> Result<Answer> {
        self.send(Method::GET, path, req).await
    }

    /// `POST`.
    pub async fn post(&self, path: &str, req: Req) -> Result<Answer> {
        self.send(Method::POST, path, req).await
    }

    /// `PATCH`.
    pub async fn patch(&self, path: &str, req: Req) -> Result<Answer> {
        self.send(Method::PATCH, path, req).await
    }

    /// `PUT`.
    pub async fn put(&self, path: &str, req: Req) -> Result<Answer> {
        self.send(Method::PUT, path, req).await
    }

    /// `DELETE`.
    pub async fn delete(&self, path: &str, req: Req) -> Result<Answer> {
        self.send(Method::DELETE, path, req).await
    }

    /// Opens a streaming answer (`GET /rt/sse`): a `200` is checked against the contract (status and media type)
    /// and its body handed back unread; any other answer is checked like [`Self::send`] and returned as an error.
    pub async fn open(
        &self,
        path: &str,
        req: Req,
    ) -> Result<(StatusCode, axum::http::HeaderMap, Body)> {
        let mut builder = Request::builder().method(Method::GET).uri(path);
        if let Some(b) = &req.bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {b}"));
        }
        for (k, v) in &req.headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        let res = self
            .router
            .clone()
            .oneshot(builder.body(Body::empty())?)
            .await?;
        let status = res.status();
        let headers = res.headers().clone();
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        if status != StatusCode::OK {
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await?;
            let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            self.contract
                .check("GET", path, status.as_u16(), &content_type, &json)
                .map_err(|e| anyhow!("contract: {e}"))?;
            bail!("GET {path}: answered {status} {json}");
        }
        self.contract
            .check("GET", path, status.as_u16(), &content_type, &Value::Null)
            .map_err(|e| anyhow!("contract: {e}"))?;
        Ok((status, headers, res.into_body()))
    }

    /// Signs `email` in by magic link on `origin` (`web` | `admin`) and returns the session token.
    pub async fn sign_in(&self, email: &str, origin: &str) -> Result<String> {
        let a = self
            .post(
                "/v1/auth/magic-link",
                Req::anonymous().json(json!({ "email": email, "origin": origin })),
            )
            .await?;
        if a.status != StatusCode::ACCEPTED {
            bail!("magic link for {email}: {} {}", a.status, a.json);
        }
        let mail = self
            .outbox
            .0
            .lock()
            .map_err(|e| anyhow!("{e}"))?
            .pop()
            .context("no sign-in mail")?;
        let token = mail
            .text
            .split("token=")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .context("no token in the mail")?
            .to_owned();
        let a = self
            .post(
                "/v1/auth/magic-link/redeem",
                Req::anonymous().json(json!({ "token": token, "origin": origin })),
            )
            .await?;
        if a.status != StatusCode::OK {
            bail!("redeem for {email}: {} {}", a.status, a.json);
        }
        a.json["session"]["token"]
            .as_str()
            .map(ToOwned::to_owned)
            .context("no session token")
    }

    /// Enrols, confirms and presents a TOTP factor on `session` through `prefix`
    /// (`/v1/provider/2fa` or `/v1/staff/2fa`); returns the base32 secret.
    pub async fn second_factor(&self, session: &str, prefix: &str) -> Result<String> {
        let a = self
            .post(&format!("{prefix}/enrol"), Req::as_(session))
            .await?;
        if a.status != StatusCode::OK {
            bail!("enrol: {} {}", a.status, a.json);
        }
        let secret = a.json["secret"].as_str().context("secret")?.to_owned();
        let a = self
            .post(
                &format!("{prefix}/confirm"),
                Req::as_(session).json(json!({ "code": totp_now(&secret, 0)? })),
            )
            .await?;
        if a.status != StatusCode::OK {
            bail!("confirm: {} {}", a.status, a.json);
        }
        Ok(secret)
    }

    /// Grants `scopes` to a (new) staff user and returns their e-mail.
    pub async fn make_staff(&self, email: &str, scopes: &[&str]) -> Result<Uuid> {
        let mut conn = self.sys.acquire().await?;
        let user = ever_ops_domain_identities::ensure_user(&mut conn, email, "Staff").await?;
        for scope in scopes {
            sqlx::query(
                "INSERT INTO staff_scope_grants (user_id, scope, granted_by, reason) VALUES ($1, $2, $1, 'test')",
            )
            .bind(user)
            .bind(scope)
            .execute(&mut *conn)
            .await?;
        }
        Ok(user)
    }
}

/// The TOTP code of `secret` (base32) now, shifted by `steps` (to avoid reusing an accepted step).
pub fn totp_now(secret: &str, steps: i64) -> Result<String> {
    let seed = ever_ops_auth::totp::base32_decode(secret).context("base32 secret")?;
    let step =
        ever_ops_auth::totp::step_of(time::OffsetDateTime::now_utc().unix_timestamp()) + steps;
    Ok(format!("{:06}", ever_ops_auth::totp::code_at(&seed, step)))
}
