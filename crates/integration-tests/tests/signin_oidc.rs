// SPDX-License-Identifier: Apache-2.0
//! OIDC sign-in end to end: the `api` router against two fake issuers ("Ever ID" and "Rauthy")
//! served over HTTP on 127.0.0.1 — discovery, an Ed25519 JWKS, and a token endpoint that checks
//! `client_secret_basic`, the redirect URI and PKCE, then answers an ID token carrying the nonce of the
//! authorize URL. Every answer is checked against `/v1/openapi.json`.
//!
//! Covers: the issuer lists on `/v1/meta`; a new person (user + identity + a 30-day `web` session); the
//! same subject again; the identity, not the e-mail, decides (a changed e-mail at the issuer); an existing
//! account by e-mail (`409 identity_link_conflict` without a verified domain — nothing written — and linked
//! once the org's domain is verified); a second subject of the same issuer for one account (`409`);
//! an unverified e-mail (`403`); state, issuer and origin mismatches (`401 oidc_state_invalid`, the code
//! never reaches the issuer); the staff origin (`403 not_staff` without a staff grant and no user
//! created; a 12-hour `admin` session with one, `prompt=login`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result, ensure};
use axum::extract::{Form, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ever_ops_integration_tests::api::{Answer, Api, Req};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the person "did" at the issuer for one authorization code.
#[derive(Clone)]
struct Grant {
    client_id: String,
    redirect_uri: String,
    challenge: String,
    claims: Value,
}

struct Issuer {
    url: String,
    key: Ed25519KeyPair,
    /// client id → secret
    clients: HashMap<String, String>,
    grants: Mutex<HashMap<String, Grant>>,
    token_requests: Mutex<u32>,
}

type Shared = Arc<Issuer>;

async fn discovery(State(i): State<Shared>) -> Json<Value> {
    Json(json!({
        "issuer": i.url,
        "authorization_endpoint": format!("{}/authorize", i.url),
        "token_endpoint": format!("{}/token", i.url),
        "jwks_uri": format!("{}/keys", i.url),
    }))
}

async fn keys(State(i): State<Shared>) -> Json<Value> {
    Json(json!({ "keys": [{
        "kty": "OKP", "crv": "Ed25519", "use": "sig", "alg": "EdDSA", "kid": "fake-1",
        "x": URL_SAFE_NO_PAD.encode(i.key.public_key().as_ref()),
    }] }))
}

fn decode_basic(headers: &HeaderMap) -> Option<(String, String)> {
    let raw = headers
        .get("authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Basic ")?;
    let pair = String::from_utf8(STANDARD.decode(raw).ok()?).ok()?;
    let (id, secret) = pair.split_once(':')?;
    let dec = |s: &str| {
        url::form_urlencoded::parse(format!("x={s}").as_bytes())
            .next()
            .map(|(_, v)| v.into_owned())
    };
    Some((dec(id)?, dec(secret)?))
}

async fn token(
    State(i): State<Shared>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    *lock(&i.token_requests) += 1;
    let refuse = |e: &str| (StatusCode::BAD_REQUEST, Json(json!({ "error": e })));
    let Some((client_id, secret)) = decode_basic(&headers) else {
        return refuse("invalid_client");
    };
    if i.clients.get(&client_id) != Some(&secret) {
        return refuse("invalid_client");
    }
    let code = form.get("code").cloned().unwrap_or_default();
    // codes work once
    let Some(grant) = lock(&i.grants).remove(&code) else {
        return refuse("invalid_grant");
    };
    let verifier = form.get("code_verifier").cloned().unwrap_or_default();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    if grant.client_id != client_id
        || form.get("redirect_uri") != Some(&grant.redirect_uri)
        || form.get("grant_type").map(String::as_str) != Some("authorization_code")
        || challenge != grant.challenge
    {
        return refuse("invalid_grant");
    }
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let mut claims = grant.claims;
    claims["iss"] = json!(i.url);
    claims["aud"] = json!([client_id, "fake-project"]);
    claims["azp"] = json!(client_id);
    claims["iat"] = json!(now);
    claims["exp"] = json!(now + 300);
    let message = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(json!({ "alg": "EdDSA", "kid": "fake-1" }).to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let sig = i.key.sign(message.as_bytes());
    let id_token = format!("{message}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()));
    (
        StatusCode::OK,
        Json(json!({ "access_token": "fake-at", "token_type": "Bearer", "id_token": id_token })),
    )
}

async fn spawn_issuer(clients: &[(&str, &str)]) -> Result<Shared> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|e| anyhow::anyhow!("{e}"))?;
    let issuer = Arc::new(Issuer {
        url,
        key: Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|e| anyhow::anyhow!("{e}"))?,
        clients: clients
            .iter()
            .map(|(id, secret)| ((*id).to_owned(), (*secret).to_owned()))
            .collect(),
        grants: Mutex::new(HashMap::new()),
        token_requests: Mutex::new(0),
    });
    let app = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/keys", get(keys))
        .route("/token", post(token))
        .with_state(Arc::clone(&issuer));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(issuer)
}

/// One person at the issuer.
struct Person<'a> {
    sub: &'a str,
    email: &'a str,
    verified: bool,
}

/// The browser's two hops, as the web server makes them: authorize → (log in at the issuer) → exchange.
async fn sign_in(
    api: &Api,
    issuer: &Issuer,
    id: &str,
    origin: &str,
    who: &Person<'_>,
) -> Result<(Answer, HashMap<String, String>)> {
    let started = api
        .post(
            &format!("/v1/auth/oidc/{id}/authorize"),
            Req::anonymous().json(json!({ "origin": origin, "return_to": "/console" })),
        )
        .await?;
    ensure!(
        started.status == StatusCode::OK,
        "authorize: {}",
        started.json
    );
    let url = url::Url::parse(started.json["authorize_url"].as_str().unwrap_or_default())?;
    ensure!(
        url.as_str()
            .starts_with(&format!("{}/authorize?", issuer.url)),
        "{url}"
    );
    let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let code = format!("code-{}", Uuid::now_v7().simple());
    lock(&issuer.grants).insert(
        code.clone(),
        Grant {
            client_id: q.get("client_id").cloned().unwrap_or_default(),
            redirect_uri: q.get("redirect_uri").cloned().unwrap_or_default(),
            challenge: q.get("code_challenge").cloned().unwrap_or_default(),
            claims: json!({
                "sub": who.sub, "nonce": q.get("nonce").cloned().unwrap_or_default(),
                "email": who.email, "email_verified": who.verified, "name": "Fake Person", "amr": ["pwd"],
            }),
        },
    );
    let finished = api
        .post(
            &format!("/v1/auth/oidc/{id}/exchange"),
            Req::anonymous()
                .header("user-agent", "test-browser")
                .json(json!({
                    "origin": origin,
                    "code": code,
                    "state": q.get("state").cloned().unwrap_or_default(),
                    "state_cookie": started.json["state_cookie"],
                })),
        )
        .await?;
    Ok((finished, q))
}

fn expect_code(a: &Answer, status: StatusCode, code: &str, what: &str) -> Result<()> {
    ensure!(
        a.status == status && a.code() == code,
        "{what}: expected {status} `{code}`, got {} {}",
        a.status,
        a.json
    );
    Ok(())
}

fn user_of(a: &Answer) -> Result<Uuid> {
    a.json["session"]["user_id"]
        .as_str()
        .context("user_id")?
        .parse()
        .context("uuid")
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn oidc_sign_in_links_identities_and_opens_sessions() -> Result<()> {
    let ever = spawn_issuer(&[
        ("ever-ops-web", "web-secret"),
        ("ever-ops-admin", "admin-secret"),
    ])
    .await?;
    let rauthy = spawn_issuer(&[("ever-ops", "rauthy-secret")]).await?;
    let web_list = format!(
        "ever_id|{}|ever-ops-web, rauthy|{}|ever-ops",
        ever.url, rauthy.url
    );
    let admin_list = format!("ever_id|{}|ever-ops-admin", ever.url);
    let api = Api::with_env(&[
        ("EVER_OPS_OIDC_ISSUERS", &web_list),
        ("EVER_OPS_OIDC_EVER_ID_CLIENT_SECRET", "web-secret"),
        ("EVER_OPS_OIDC_RAUTHY_CLIENT_SECRET", "rauthy-secret"),
        ("EVER_OPS_OIDC_ADMIN_ISSUERS", &admin_list),
        ("EVER_OPS_OIDC_ADMIN_EVER_ID_CLIENT_SECRET", "admin-secret"),
    ])
    .await?;
    let t = api.world.t.clone();

    // ── the switch, as the sign-in pages read it ─────────────────────────────────────────────────
    let meta = api.get("/v1/meta", Req::anonymous()).await?;
    ensure!(meta.json["auth"]["magic_link"] == true, "{}", meta.json);
    ensure!(
        meta.json["auth"]["oidc"] == json!(["ever_id", "rauthy"]),
        "{}",
        meta.json
    );
    ensure!(
        meta.json["auth"]["oidc_admin"] == json!(["ever_id"]),
        "{}",
        meta.json
    );

    // ── a new person: user + identity + web session ──────────────────────────────────────────────
    let ada = Person {
        sub: "300000000000000001",
        email: "Ada@Newcomer.test",
        verified: true,
    };
    let (first, q) = sign_in(&api, &ever, "ever_id", "web", &ada).await?;
    ensure!(first.status == StatusCode::OK, "new person: {}", first.json);
    ensure!(first.json["session"]["new_user"] == true);
    ensure!(first.json["return_to"] == "/console");
    ensure!(
        q.get("redirect_uri").map(String::as_str)
            == Some("http://localhost:3000/v1/auth/oidc/ever_id/callback")
    );
    ensure!(
        !q.contains_key("prompt"),
        "no forced login on the web origin"
    );
    let ada_id = user_of(&first)?;
    let token = first.json["session"]["token"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let me = api.get("/v1/me", Req::as_(&token)).await?;
    ensure!(
        me.json["user"]["email"] == "ada@newcomer.test",
        "{}",
        me.json
    );
    ensure!(
        me.json["user"]["display_name"] == "Fake Person",
        "{}",
        me.json
    );
    let row = sqlx::query_as::<_, (String, String, String, bool)>(
        "SELECT issuer::text, subject, linked_by, is_primary FROM identities WHERE user_id = $1",
    )
    .bind(ada_id)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        row == (
            "ever_id".to_owned(),
            ada.sub.to_owned(),
            "self".to_owned(),
            true
        ),
        "{row:?}"
    );
    let sub_cache: Option<String> =
        sqlx::query_scalar("SELECT ever_id_sub FROM users WHERE id = $1")
            .bind(ada_id)
            .fetch_one(&api.sys)
            .await?;
    ensure!(
        sub_cache.as_deref() == Some(ada.sub),
        "users.ever_id_sub cache"
    );
    let (issuer, origin, amr, ua, days): (String, String, Vec<String>, Option<String>, f64) =
        sqlx::query_as(
            "SELECT issuer, origin, amr, user_agent, \
                    extract(epoch FROM expires_at - now())::float8 / 86400 FROM auth_sessions WHERE user_id = $1",
        )
        .bind(ada_id)
        .fetch_one(&api.sys)
        .await?;
    ensure!(
        issuer == "ever_id" && origin == "web" && amr == ["pwd"],
        "{issuer} {origin} {amr:?}"
    );
    ensure!(ua.as_deref() == Some("test-browser"));
    ensure!(
        (29.9..=30.0).contains(&days),
        "web session lasts 30 days: {days}"
    );

    // ── the same subject again; the identity decides even when the e-mail changed at the issuer ──
    let renamed = Person {
        email: "ada.lovelace@newcomer.test",
        ..ada
    };
    let (again, _) = sign_in(&api, &ever, "ever_id", "web", &renamed).await?;
    ensure!(again.status == StatusCode::OK, "{}", again.json);
    ensure!(again.json["session"]["new_user"] == false);
    ensure!(user_of(&again)? == ada_id, "same subject, same user");

    // ── the same person through Rauthy: the e-mail has an account, no verified domain → staff decide ──
    let (rauthy_ada, _) = sign_in(
        &api,
        &rauthy,
        "rauthy",
        "web",
        &Person {
            sub: "ever-ada",
            email: "ada@newcomer.test",
            verified: true,
        },
    )
    .await?;
    expect_code(
        &rauthy_ada,
        StatusCode::CONFLICT,
        "identity_link_conflict",
        "no verified domain",
    )?;
    let identities: i64 = sqlx::query_scalar("SELECT count(*) FROM identities WHERE user_id = $1")
        .bind(ada_id)
        .fetch_one(&api.sys)
        .await?;
    ensure!(identities == 1, "nothing was linked: {identities}");

    // ── an existing member of an org whose domain is verified: linked by e-mail ─────────────────
    sqlx::query(
        "UPDATE organizations SET email_domain = 'example.test', email_domain_verified_at = now() WHERE id = $1",
    )
    .bind(t.org_a)
    .execute(&api.sys)
    .await?;
    let buyer_a = Person {
        sub: "ever-buyer-a",
        email: &t.org_a_owner.1,
        verified: true,
    };
    let (linked, _) = sign_in(&api, &rauthy, "rauthy", "web", &buyer_a).await?;
    ensure!(
        linked.status == StatusCode::OK,
        "verified domain: {}",
        linked.json
    );
    ensure!(
        user_of(&linked)? == t.org_a_owner.0,
        "linked to the existing account"
    );
    ensure!(linked.json["session"]["new_user"] == false);
    let linked_by: String = sqlx::query_scalar(
        "SELECT linked_by FROM identities WHERE issuer_url = $1 AND subject = 'ever-buyer-a'",
    )
    .bind(&rauthy.url)
    .fetch_one(&api.sys)
    .await?;
    ensure!(linked_by == "email_match");
    // Ever ID for the same account links too (one identity per issuer)
    let (both, _) = sign_in(
        &api,
        &ever,
        "ever_id",
        "web",
        &Person {
            sub: "300000000000000002",
            email: &t.org_a_owner.1,
            verified: true,
        },
    )
    .await?;
    ensure!(
        both.status == StatusCode::OK && user_of(&both)? == t.org_a_owner.0,
        "{}",
        both.json
    );
    // a second Rauthy subject for the same account: the slot is taken
    let (second, _) = sign_in(
        &api,
        &rauthy,
        "rauthy",
        "web",
        &Person {
            sub: "ever-buyer-a-2",
            email: &t.org_a_owner.1,
            verified: true,
        },
    )
    .await?;
    expect_code(
        &second,
        StatusCode::CONFLICT,
        "identity_link_conflict",
        "subject already bound elsewhere",
    )?;
    // an org without a verified domain still conflicts
    let (b, _) = sign_in(
        &api,
        &ever,
        "ever_id",
        "web",
        &Person {
            sub: "300000000000000003",
            email: "buyer-b@example.test",
            verified: true,
        },
    )
    .await?;
    expect_code(
        &b,
        StatusCode::CONFLICT,
        "identity_link_conflict",
        "org B: unverified domain",
    )?;

    // ── an unverified e-mail is refused ────────────────────────────────────────────────────────────
    let (unverified, _) = sign_in(
        &api,
        &ever,
        "ever_id",
        "web",
        &Person {
            sub: "300000000000000004",
            email: "grace@newcomer.test",
            verified: false,
        },
    )
    .await?;
    expect_code(
        &unverified,
        StatusCode::FORBIDDEN,
        "email_unverified",
        "email_verified false",
    )?;

    // ── state, issuer and origin mismatches never reach the issuer's token endpoint ─────────────
    let before = *lock(&ever.token_requests) + *lock(&rauthy.token_requests);
    let started = api
        .post(
            "/v1/auth/oidc/ever_id/authorize",
            Req::anonymous().json(json!({ "origin": "web" })),
        )
        .await?;
    let url = url::Url::parse(started.json["authorize_url"].as_str().unwrap_or_default())?;
    let state = url
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    for (path, origin, state, what) in [
        (
            "/v1/auth/oidc/ever_id/exchange",
            "web",
            "another-state",
            "state",
        ),
        (
            "/v1/auth/oidc/rauthy/exchange",
            "web",
            state.as_str(),
            "issuer",
        ),
        (
            "/v1/auth/oidc/ever_id/exchange",
            "admin",
            state.as_str(),
            "origin",
        ),
    ] {
        let a = api
            .post(
                path,
                Req::anonymous().json(json!({
                    "origin": origin, "code": "c", "state": state, "state_cookie": started.json["state_cookie"],
                })),
            )
            .await?;
        expect_code(&a, StatusCode::UNAUTHORIZED, "oidc_state_invalid", what)?;
    }
    ensure!(
        *lock(&ever.token_requests) + *lock(&rauthy.token_requests) == before,
        "no code was sent to an issuer"
    );

    // ── the staff origin ───────────────────────────────────────────────────────────────────────────
    expect_code(
        &api.post(
            "/v1/auth/oidc/rauthy/authorize",
            Req::anonymous().json(json!({ "origin": "admin" })),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "rauthy is not offered on the staff origin",
    )?;
    let (stranger, _) = sign_in(
        &api,
        &ever,
        "ever_id",
        "admin",
        &Person {
            sub: "300000000000000005",
            email: "stranger@newcomer.test",
            verified: true,
        },
    )
    .await?;
    expect_code(
        &stranger,
        StatusCode::FORBIDDEN,
        "not_staff",
        "unknown e-mail",
    )?;
    let created: i64 =
        sqlx::query_scalar("SELECT count(*) FROM users WHERE email = 'stranger@newcomer.test'")
            .fetch_one(&api.sys)
            .await?;
    ensure!(created == 0, "a staff sign-in never creates a user");
    let (ada_admin, _) = sign_in(&api, &ever, "ever_id", "admin", &ada).await?;
    expect_code(
        &ada_admin,
        StatusCode::FORBIDDEN,
        "not_staff",
        "a customer is not staff",
    )?;
    sqlx::query(
        "INSERT INTO staff_scope_grants (user_id, scope, granted_by, reason) VALUES ($1, 'platform.read_all', $1, 'test')",
    )
    .bind(t.provider_a_owner.0)
    .execute(&api.sys)
    .await?;
    let staff = Person {
        sub: "300000000000000006",
        email: &t.provider_a_owner.1,
        verified: true,
    };
    let (staff_in, q) = sign_in(&api, &ever, "ever_id", "admin", &staff).await?;
    ensure!(
        staff_in.status == StatusCode::OK,
        "staff: {}",
        staff_in.json
    );
    ensure!(user_of(&staff_in)? == t.provider_a_owner.0);
    ensure!(q.get("client_id").map(String::as_str) == Some("ever-ops-admin"));
    ensure!(
        q.get("prompt").map(String::as_str) == Some("login"),
        "no silent SSO into admin"
    );
    ensure!(
        q.get("redirect_uri").map(String::as_str)
            == Some("http://localhost:3000/admin/v1/auth/oidc/ever_id/callback")
    );
    let hours: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM expires_at - now())::float8 / 3600 FROM auth_sessions \
         WHERE user_id = $1 AND origin = 'admin' AND issuer = 'ever_id'",
    )
    .bind(t.provider_a_owner.0)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        (11.9..=12.0).contains(&hours),
        "staff sessions last 12 hours: {hours}"
    );

    api.world.db.drop_database().await?;
    Ok(())
}
