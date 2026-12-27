// SPDX-License-Identifier: Apache-2.0
//! The magic-link sign-in end to end through the `api` router, then the T6 / T10 skeletons over
//! HTTP: another tenant's resources answer 404, one's own answer 200. Also: the honeypot, the
//! hosted-only routes answering `404 feature_disabled`, and the OpenAPI document carrying no
//! commerce route (M9 at the API level).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ever_ops_api::{ApiConfig, ApiState};
use ever_ops_core::env::Env;
use ever_ops_core::roles::{Mode, Role};
use ever_ops_integration_tests::world;
use ever_ops_notifier_api::{Mail, MailSender, NotifyError};
use tower::ServiceExt as _;

#[derive(Default)]
struct Outbox(Mutex<Vec<Mail>>);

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

fn env(pairs: &[(&str, &str)]) -> Env<HashMap<String, String>> {
    Env::from_source(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    )
}

async fn call(
    app: &axum::Router,
    req: Request<Body>,
) -> anyhow::Result<(StatusCode, serde_json::Value)> {
    let res = app.clone().oneshot(req).await?;
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await?;
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    Ok((status, json))
}

fn post(uri: &str, body: &serde_json::Value) -> anyhow::Result<Request<Body>> {
    Ok(Request::post(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?)
}

fn get(uri: &str, session: &str) -> anyhow::Result<Request<Body>> {
    Ok(Request::get(uri)
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())?)
}

async fn sign_in(app: &axum::Router, outbox: &Outbox, email: &str) -> anyhow::Result<String> {
    let (status, _) = call(
        app,
        post(
            "/v1/auth/magic-link",
            &serde_json::json!({ "email": email }),
        )?,
    )
    .await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    let mail = outbox
        .0
        .lock()
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .pop()
        .ok_or_else(|| anyhow::anyhow!("no mail"))?;
    assert_eq!(mail.to, email);
    let token = mail
        .text
        .split("token=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .ok_or_else(|| anyhow::anyhow!("no token in the mail"))?
        .to_owned();
    assert!(
        mail.text
            .contains("http://localhost:3000/auth/magic?token="),
        "link points at the public origin"
    );
    let (status, body) = call(
        app,
        post(
            "/v1/auth/magic-link/redeem",
            &serde_json::json!({ "token": token }),
        )?,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    // A link works once.
    let (again, _) = call(
        app,
        post(
            "/v1/auth/magic-link/redeem",
            &serde_json::json!({ "token": token }),
        )?,
    )
    .await?;
    assert_eq!(again, StatusCode::UNAUTHORIZED);
    Ok(body["session"]["token"]
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn magic_link_sign_in_and_http_isolation() -> anyhow::Result<()> {
    let w = world().await?;
    let app_pool = ever_ops_db::connect(&w.db.app_url, 4, "test:app").await?;
    let sys_pool = ever_ops_db::connect(&w.db.worker_url, 4, "test:sys").await?;
    let outbox = Arc::new(Outbox::default());
    let e = env(&[
        ("EVER_OPS_MODE", "selfhost"),
        ("EVER_OPS_PUBLIC_URL", "http://localhost:3000"),
    ]);
    let state = ApiState::new(
        app_pool,
        sys_pool,
        outbox.clone(),
        ever_ops_plugin_host::Host::from_env(&e, Mode::Selfhost)?,
        ApiConfig::from_env(&e)?,
        ever_ops_auth::issuers::from_env(&e)?,
        vec![Role::Api, Role::Hooks],
    );
    let api = ever_ops_api::api_router(state.clone());
    let hooks = ever_ops_api::hooks_router(state);

    // Honeypot: accepted, nothing sent.
    let (status, _) = call(
        &api,
        post(
            "/v1/auth/magic-link",
            &serde_json::json!({ "email": "bot@example.test", "website": "x" }),
        )?,
    )
    .await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(
        outbox
            .0
            .lock()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .is_empty(),
        "honeypot must not send mail"
    );

    // A new person signs in and is created.
    let newcomer = sign_in(&api, &outbox, "newcomer@example.test").await?;
    let (status, me) = call(&api, get("/v1/me", &newcomer)?).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["user"]["email"], "newcomer@example.test");
    assert_eq!(me["orgs"].as_array().map(Vec::len), Some(0));

    // T6 — customer isolation over HTTP.
    let buyer_a = sign_in(&api, &outbox, &w.t.org_a_owner.1).await?;
    let (own, body) = call(
        &api,
        get(&format!("/v1/client/orgs/{}/members", w.t.org_a), &buyer_a)?,
    )
    .await?;
    assert_eq!(own, StatusCode::OK, "{body}");
    let (foreign, body) = call(
        &api,
        get(&format!("/v1/client/orgs/{}/members", w.t.org_b), &buyer_a)?,
    )
    .await?;
    assert_eq!(foreign, StatusCode::NOT_FOUND, "{body}");

    // T10 — provider isolation over HTTP: another provider's slug is refused outright; the own
    // provider needs the owner's second factor first.
    let owner_a = sign_in(&api, &outbox, &w.t.provider_a_owner.1).await?;
    let (own, body) = call(&api, get("/v1/provider/agency-a/members", &owner_a)?).await?;
    assert_eq!(own, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "factor_not_enrolled");
    let (foreign, body) = call(&api, get("/v1/provider/agency-b/members", &owner_a)?).await?;
    assert_eq!(foreign, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "not_provider_member");
    let (status, me) = call(&api, get("/v1/me", &owner_a)?).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["providers"].as_array().map(Vec::len), Some(1));

    // Sign-out revokes the session.
    let (status, _) = call(
        &api,
        Request::post("/v1/auth/sign-out")
            .header(header::AUTHORIZATION, format!("Bearer {owner_a}"))
            .body(Body::empty())?,
    )
    .await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&api, get("/v1/me", &owner_a)?).await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Hosted-only / flagged routes: 404 feature_disabled, absent from OpenAPI; no commerce route.
    let (status, body) = call(
        &hooks,
        post("/v1/webhooks/stripe/connect", &serde_json::json!({}))?,
    )
    .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "feature_disabled");
    let (status, doc) = call(&api, Request::get("/v1/openapi.json").body(Body::empty())?).await?;
    assert_eq!(status, StatusCode::OK);
    let paths: Vec<String> = doc["paths"]
        .as_object()
        .map(|p| p.keys().cloned().collect())
        .unwrap_or_default();
    assert!(paths.iter().any(|p| p == "/v1/auth/magic-link"));
    assert!(
        !paths.iter().any(|p| p.contains("stripe")),
        "flagged-off route listed: {paths:?}"
    );
    // Same rule as tools/check-no-commerce.mjs: no path SEGMENT names commerce (the read-only
    // `…/price-mirror` of the Ever Now listing is a mirror, not a price route).
    for word in [
        "checkout",
        "checkouts",
        "payment",
        "payments",
        "price",
        "prices",
        "pricing",
        "fee",
        "fees",
        "invoice",
        "invoices",
        "charge",
        "charges",
        "refund",
        "refunds",
        "cart",
        "carts",
    ] {
        assert!(
            !paths.iter().any(|p| p.split('/').any(|seg| seg == word)),
            "commerce route `{word}` in {paths:?}"
        );
    }

    w.db.drop_database().await?;
    Ok(())
}
