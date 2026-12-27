// SPDX-License-Identifier: Apache-2.0
//! The relying party against a fake issuer: the authorize URL, the state checks (mismatch, tampering,
//! another issuer, another origin, age), the ID-token checks, JWKS rotation, the e-mail rules, and a
//! fixed RS256 vector (public key and token only; the private key was thrown away).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::{Value, json};

use super::*;
use crate::issuers::{ClientSecret, OidcIssuer, SignInMethods};

const ISS: &str = "https://id.example";
const RAUTHY_ISS: &str = "https://rauthy.example/auth/v1";
/// ZITADEL-like client id: the `@` must be form-encoded in the Basic header (RFC 6749 §2.3.1).
const CLIENT: &str = "3123@ever-ops";
const SUB: &str = "312345678901234567";

fn ok<T, E: std::fmt::Debug>(r: Result<T, E>) -> T {
    r.unwrap_or_else(|e| panic!("{e:?}"))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the fake issuer answers and what it saw.
#[derive(Default)]
struct Issuer {
    discovery_iss: Mutex<String>,
    /// JWKS answers in order; the last one repeats.
    jwks: Mutex<Vec<Value>>,
    jwks_calls: AtomicUsize,
    token: Mutex<Option<(u16, Value)>>,
    userinfo: Mutex<Option<Value>>,
    form: Mutex<Vec<(String, String)>>,
    authorization: Mutex<String>,
    bearer: Mutex<Option<String>>,
}

#[derive(Clone)]
struct Fake(Arc<Issuer>);

fn reply(status: u16, body: &Value) -> HttpReply {
    HttpReply {
        status,
        body: serde_json::to_vec(body).unwrap_or_default(),
    }
}

impl Fake {
    fn answer_get(&self, url: &str, bearer: Option<&str>) -> Result<HttpReply, String> {
        let i = &self.0;
        if url == format!("{ISS}/.well-known/openid-configuration") {
            let issuer = lock(&i.discovery_iss).clone();
            return Ok(reply(
                200,
                &json!({
                    "issuer": issuer,
                    "authorization_endpoint": format!("{ISS}/oauth/v2/authorize"),
                    "token_endpoint": format!("{ISS}/oauth/v2/token"),
                    "jwks_uri": format!("{ISS}/oauth/v2/keys"),
                    "userinfo_endpoint": format!("{ISS}/oidc/v1/userinfo"),
                }),
            ));
        }
        if url == format!("{ISS}/oauth/v2/keys") {
            let n = i.jwks_calls.fetch_add(1, Ordering::SeqCst);
            let answers = lock(&i.jwks);
            let body = answers
                .get(n)
                .or_else(|| answers.last())
                .cloned()
                .unwrap_or_else(|| json!({ "keys": [] }));
            return Ok(reply(200, &body));
        }
        if url == format!("{ISS}/oidc/v1/userinfo") {
            *lock(&i.bearer) = bearer.map(str::to_owned);
            return Ok(match lock(&i.userinfo).clone() {
                Some(v) => reply(200, &v),
                None => reply(404, &json!({})),
            });
        }
        Err(format!("unexpected GET {url}"))
    }

    fn answer_post(
        &self,
        url: &str,
        authorization: &str,
        form: &[(&str, &str)],
    ) -> Result<HttpReply, String> {
        if url != format!("{ISS}/oauth/v2/token") {
            return Err(format!("unexpected POST {url}"));
        }
        let i = &self.0;
        authorization.clone_into(&mut lock(&i.authorization));
        *lock(&i.form) = form
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let (status, body) = lock(&i.token)
            .clone()
            .unwrap_or((500, json!({ "error": "server_error" })));
        Ok(reply(status, &body))
    }
}

impl OidcHttp for Fake {
    fn get(
        &self,
        url: &str,
        bearer: Option<&str>,
    ) -> impl Future<Output = Result<HttpReply, String>> + Send {
        std::future::ready(self.answer_get(url, bearer))
    }

    fn post_form(
        &self,
        url: &str,
        authorization: &str,
        form: &[(&str, &str)],
    ) -> impl Future<Output = Result<HttpReply, String>> + Send {
        std::future::ready(self.answer_post(url, authorization, form))
    }
}

/// An Ed25519 signing key of the fake issuer.
struct Signer {
    kp: Ed25519KeyPair,
    kid: String,
}

impl Signer {
    fn new(kid: &str) -> Self {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = ok(Ed25519KeyPair::generate_pkcs8(&rng));
        Self {
            kp: ok(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())),
            kid: kid.to_owned(),
        }
    }

    fn jwk(&self) -> Value {
        json!({
            "kty": "OKP", "crv": "Ed25519", "use": "sig", "alg": "EdDSA", "kid": self.kid,
            "x": URL_SAFE_NO_PAD.encode(self.kp.public_key().as_ref()),
        })
    }

    fn sign_with_header(&self, header: &Value, claims: &Value) -> String {
        let message = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let sig = self.kp.sign(message.as_bytes());
        format!("{message}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()))
    }

    fn sign(&self, claims: &Value) -> String {
        self.sign_with_header(
            &json!({ "alg": "EdDSA", "kid": self.kid, "typ": "JWT" }),
            claims,
        )
    }
}

fn client(id: &str, url: &str, client_id: &str, secret: &str) -> OidcIssuer {
    OidcIssuer {
        id: id.to_owned(),
        url: url.to_owned(),
        client_id: client_id.to_owned(),
        client_secret: ClientSecret::new(secret),
    }
}

fn setup() -> (Arc<Issuer>, RelyingParty<Fake>, Signer) {
    let signer = Signer::new("k1");
    let issuer = Arc::new(Issuer::default());
    ISS.clone_into(&mut lock(&issuer.discovery_iss));
    lock(&issuer.jwks).push(json!({ "keys": [signer.jwk()] }));
    let methods = SignInMethods {
        magic_link: true,
        oidc: vec![
            client("ever_id", ISS, CLIENT, "web-secret"),
            client("rauthy", RAUTHY_ISS, "ever-ops", "rauthy-secret"),
        ],
        admin_oidc: vec![client("ever_id", ISS, "ever-ops-admin", "admin-secret")],
    };
    let rp = RelyingParty::new(
        Fake(Arc::clone(&issuer)),
        methods,
        "https://ops.example/",
        "https://ops-admin.example",
    );
    (issuer, rp, signer)
}

async fn start(
    rp: &RelyingParty<Fake>,
    origin: Origin,
    id: &str,
    back: Option<&str>,
) -> (Authorization, HashMap<String, String>) {
    let auth = ok(rp.authorize(origin, id, back, false).await);
    let url = ok(url::Url::parse(&auth.url));
    let query = url.query_pairs().into_owned().collect();
    (auth, query)
}

fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

fn claims(nonce: &str) -> Value {
    json!({
        "iss": ISS, "sub": SUB, "aud": [CLIENT, "312345678901234500"], "azp": CLIENT,
        "exp": now() + 300, "iat": now(), "nonce": nonce,
        "email": "Ada@Example.COM", "email_verified": true, "name": "Ada Lovelace",
        "amr": ["pwd", "mfa"], "auth_time": now() - 30,
    })
}

fn answer(issuer: &Issuer, id_token: &str) {
    *lock(&issuer.token) = Some((
        200,
        json!({ "access_token": "at-1", "token_type": "Bearer", "id_token": id_token }),
    ));
}

#[tokio::test]
async fn authorize_url_carries_pkce_state_nonce_and_the_per_issuer_callback() {
    let (_, rp, _) = setup();
    let (auth, q) = start(&rp, Origin::Web, "ever_id", Some("/console?x=1")).await;
    assert!(
        auth.url.starts_with(&format!("{ISS}/oauth/v2/authorize?")),
        "{}",
        auth.url
    );
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], CLIENT);
    assert_eq!(
        q["redirect_uri"],
        "https://ops.example/v1/auth/oidc/ever_id/callback"
    );
    assert_eq!(q["scope"], "openid email profile");
    assert_eq!(q["code_challenge_method"], "S256");
    for key in ["code_challenge", "state", "nonce"] {
        assert_eq!(q[key].len(), 43, "{key} is 256 bits, base64url");
    }
    assert!(
        !q.contains_key("prompt"),
        "no forced login on the web origin"
    );
    assert_eq!(auth.max_age_s, STATE_TTL_SECS);
    // the cookie value is sealed: neither state nor nonce shows
    assert!(!auth.state_cookie.contains(&q["state"]) && !auth.state_cookie.contains(&q["nonce"]));
    // fresh values every time
    let (_, again) = start(&rp, Origin::Web, "ever_id", None).await;
    for key in ["code_challenge", "state", "nonce"] {
        assert_ne!(q[key], again[key]);
    }
    // the staff origin: its own client and callback, and always a fresh login
    let (_, admin) = start(&rp, Origin::Admin, "ever_id", None).await;
    assert_eq!(admin["client_id"], "ever-ops-admin");
    assert_eq!(
        admin["redirect_uri"],
        "https://ops-admin.example/v1/auth/oidc/ever_id/callback"
    );
    assert_eq!(admin["prompt"], "login");
    // step-up on the web origin
    let forced = ok(rp.authorize(Origin::Web, "ever_id", None, true).await);
    assert!(forced.url.contains("prompt=login"));
    // only the issuers listed for an origin
    for (origin, id) in [
        (Origin::Admin, "rauthy"),
        (Origin::Web, "google"),
        (Origin::Web, "magic_link"),
    ] {
        assert!(
            matches!(
                rp.authorize(origin, id, None, false).await,
                Err(AuthError::OidcIssuerUnknown(_))
            ),
            "{id}"
        );
    }
}

#[tokio::test]
async fn a_round_trip_verifies_the_id_token_and_returns_the_identity() {
    let (issuer, rp, signer) = setup();
    let (auth, q) = start(&rp, Origin::Web, "ever_id", Some("/console?x=1")).await;
    answer(&issuer, &signer.sign(&claims(&q["nonce"])));
    let (who, back) = ok(rp
        .exchange(
            Origin::Web,
            "ever_id",
            "code-1",
            &q["state"],
            &auth.state_cookie,
        )
        .await);
    assert_eq!(back, "/console?x=1");
    assert_eq!(who.issuer_id, "ever_id");
    assert_eq!(who.issuer_url, ISS);
    assert_eq!(who.subject, SUB);
    assert_eq!(who.email, "ada@example.com", "normalised");
    assert_eq!(who.name.as_deref(), Some("Ada Lovelace"));
    assert_eq!(who.amr, ["pwd", "mfa"]);
    assert!(who.auth_time.is_some());
    // the token request: client_secret_basic (form-encoded id), the code, the callback, the verifier
    let form: HashMap<String, String> = lock(&issuer.form).iter().cloned().collect();
    assert_eq!(form["grant_type"], "authorization_code");
    assert_eq!(form["code"], "code-1");
    assert_eq!(
        form["redirect_uri"],
        "https://ops.example/v1/auth/oidc/ever_id/callback"
    );
    assert_eq!(code_challenge(&form["code_verifier"]), q["code_challenge"]);
    assert_eq!(
        *lock(&issuer.authorization),
        format!("Basic {}", STANDARD.encode("3123%40ever-ops:web-secret"))
    );
    assert!(
        !form.contains_key("client_secret"),
        "the secret travels in the header only"
    );
    // no return path → the default landing
    let (auth, q) = start(&rp, Origin::Web, "ever_id", Some("//evil.example")).await;
    answer(&issuer, &signer.sign(&claims(&q["nonce"])));
    let (_, back) = ok(rp
        .exchange(
            Origin::Web,
            "ever_id",
            "code-2",
            &q["state"],
            &auth.state_cookie,
        )
        .await);
    assert_eq!(back, DEFAULT_RETURN);
}

#[tokio::test]
async fn state_checks_refuse_mismatch_tampering_other_issuers_origins_and_age() {
    let (issuer, rp, signer) = setup();
    let (auth, q) = start(&rp, Origin::Web, "ever_id", None).await;
    answer(&issuer, &signer.sign(&claims(&q["nonce"])));
    let mut tampered = auth.state_cookie.clone();
    let last = tampered
        .pop()
        .map_or('0', |c| if c == '0' { '1' } else { '0' });
    tampered.push(last);
    let refused = [
        // another state
        (
            Origin::Web,
            "ever_id",
            "not-the-state".to_owned(),
            auth.state_cookie.clone(),
        ),
        // a tampered or missing cookie
        (Origin::Web, "ever_id", q["state"].clone(), tampered),
        (Origin::Web, "ever_id", q["state"].clone(), String::new()),
        (Origin::Web, "ever_id", q["state"].clone(), "x.y".to_owned()),
        // an Ever ID attempt finished at the Rauthy callback
        (
            Origin::Web,
            "rauthy",
            q["state"].clone(),
            auth.state_cookie.clone(),
        ),
        // a web attempt finished on the staff origin
        (
            Origin::Admin,
            "ever_id",
            q["state"].clone(),
            auth.state_cookie.clone(),
        ),
    ];
    for (origin, id, state, cookie) in refused {
        let result = rp.exchange(origin, id, "code-1", &state, &cookie).await;
        assert!(
            matches!(result, Err(AuthError::OidcState)),
            "{origin:?} {id}: {result:?}"
        );
    }
    // an expired attempt, sealed with the right key
    let web = ok(rp.issuer(Origin::Web, "ever_id"));
    let old = Pending {
        v: 1,
        iss: "ever_id".to_owned(),
        o: "web".to_owned(),
        s: "s".to_owned(),
        n: "n".to_owned(),
        cv: "v".to_owned(),
        r: "/".to_owned(),
        exp: now() - 1,
    };
    let sealed = ok(ok(state_key(web)).seal(
        &state_aad(Origin::Web, "ever_id"),
        &ok(serde_json::to_vec(&old)),
    ));
    let cookie = format!("{}.{}", sealed.nonce, sealed.ct);
    assert!(matches!(
        rp.exchange(Origin::Web, "ever_id", "code-1", "s", &cookie)
            .await,
        Err(AuthError::OidcState)
    ));
    assert!(
        lock(&issuer.form).is_empty(),
        "no code was ever sent to the issuer"
    );
}

#[tokio::test]
async fn every_id_token_check_refuses() {
    let (issuer, rp, signer) = setup();
    let (auth, q) = start(&rp, Origin::Web, "ever_id", None).await;
    let good = claims(&q["nonce"]);
    let mutate = |key: &str, value: Value| {
        let mut c = good.clone();
        c[key] = value;
        c
    };
    let mut cases = vec![
        ("issuer", mutate("iss", json!("https://evil.example"))),
        ("audience", mutate("aud", json!("someone-else"))),
        ("authorized party", mutate("azp", json!("someone-else"))),
        ("expired", mutate("exp", json!(now() - 3600))),
        ("issued in the future", mutate("iat", json!(now() + 3600))),
        ("nonce", mutate("nonce", json!("another-nonce"))),
        ("subject", mutate("sub", json!(""))),
    ]
    .into_iter()
    .map(|(what, c)| (what, signer.sign(&c)))
    .collect::<Vec<_>>();
    // the right kid, the wrong key
    cases.push(("signature", Signer::new("k1").sign(&good)));
    // no signature algorithm, an HMAC, a stripped signature
    let unsigned = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(json!({ "alg": "none" }).to_string()),
        URL_SAFE_NO_PAD.encode(good.to_string())
    );
    cases.push(("alg none", unsigned));
    cases.push((
        "alg HS256",
        signer.sign_with_header(&json!({ "alg": "HS256", "kid": "k1" }), &good),
    ));
    cases.push(("not a JWS", "abc".to_owned()));
    for (what, token) in cases {
        answer(&issuer, &token);
        let result = rp
            .exchange(
                Origin::Web,
                "ever_id",
                "code-1",
                &q["state"],
                &auth.state_cookie,
            )
            .await;
        assert!(
            matches!(result, Err(AuthError::OidcRejected(_))),
            "{what}: {result:?}"
        );
    }
    // the control: the unmutated token passes
    answer(&issuer, &signer.sign(&good));
    assert!(
        rp.exchange(
            Origin::Web,
            "ever_id",
            "code-1",
            &q["state"],
            &auth.state_cookie
        )
        .await
        .is_ok()
    );
}

#[tokio::test]
async fn a_rotated_key_refetches_the_jwks_once() {
    let (issuer, rp, signer) = setup();
    let rotated = Signer::new("k2");
    lock(&issuer.jwks).push(json!({ "keys": [signer.jwk(), rotated.jwk()] }));
    let (auth, q) = start(&rp, Origin::Web, "ever_id", None).await;
    assert_eq!(issuer.jwks_calls.load(Ordering::SeqCst), 1);
    answer(&issuer, &rotated.sign(&claims(&q["nonce"])));
    assert!(
        rp.exchange(
            Origin::Web,
            "ever_id",
            "code-1",
            &q["state"],
            &auth.state_cookie
        )
        .await
        .is_ok()
    );
    assert_eq!(issuer.jwks_calls.load(Ordering::SeqCst), 2);
    // a made-up kid right after a forced refresh: refused without another fetch
    answer(&issuer, &Signer::new("k3").sign(&claims(&q["nonce"])));
    assert!(matches!(
        rp.exchange(
            Origin::Web,
            "ever_id",
            "code-1",
            &q["state"],
            &auth.state_cookie
        )
        .await,
        Err(AuthError::OidcRejected(_))
    ));
    assert_eq!(issuer.jwks_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn the_email_must_be_verified_and_userinfo_fills_the_gaps() {
    let (issuer, rp, signer) = setup();
    let (auth, q) = start(&rp, Origin::Web, "ever_id", None).await;
    let exchange = || {
        rp.exchange(
            Origin::Web,
            "ever_id",
            "code-1",
            &q["state"],
            &auth.state_cookie,
        )
    };

    let mut unverified = claims(&q["nonce"]);
    unverified["email_verified"] = json!(false);
    answer(&issuer, &signer.sign(&unverified));
    assert!(matches!(exchange().await, Err(AuthError::EmailUnverified)));

    // no e-mail claims in the ID token: userinfo (with the access token) supplies them
    let mut bare = claims(&q["nonce"]);
    if let Some(map) = bare.as_object_mut() {
        map.remove("email");
        map.remove("email_verified");
        map.remove("name");
    }
    answer(&issuer, &signer.sign(&bare));
    *lock(&issuer.userinfo) = Some(json!({
        "sub": SUB, "email": "grace@example.com", "email_verified": "true", "given_name": "Grace", "family_name": "Hopper",
    }));
    let (who, _) = ok(exchange().await);
    assert_eq!(who.email, "grace@example.com");
    assert_eq!(who.name.as_deref(), Some("Grace Hopper"));
    assert_eq!(lock(&issuer.bearer).as_deref(), Some("at-1"));

    // userinfo about somebody else is refused
    *lock(&issuer.userinfo) =
        Some(json!({ "sub": "999", "email": "x@example.com", "email_verified": true }));
    assert!(matches!(exchange().await, Err(AuthError::OidcRejected(_))));
}

#[tokio::test]
async fn discovery_must_name_the_configured_issuer() {
    let (issuer, rp, _) = setup();
    "https://evil.example".clone_into(&mut lock(&issuer.discovery_iss));
    assert!(matches!(
        rp.authorize(Origin::Web, "ever_id", None, false).await,
        Err(AuthError::OidcUnavailable(_))
    ));
}

#[tokio::test]
async fn a_refused_code_is_a_rejection_that_leaks_nothing() {
    let (issuer, rp, _) = setup();
    let (auth, q) = start(&rp, Origin::Web, "ever_id", None).await;
    *lock(&issuer.token) = Some((
        400,
        json!({ "error": "invalid_grant", "error_description": "code code-1 is unknown" }),
    ));
    let err = rp
        .exchange(
            Origin::Web,
            "ever_id",
            "code-1",
            &q["state"],
            &auth.state_cookie,
        )
        .await
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(err.contains("invalid_grant"), "{err}");
    let secrets: [&str; 4] = [
        "code-1",
        "web-secret",
        q["state"].as_str(),
        auth.state_cookie.as_str(),
    ];
    for secret in secrets {
        assert!(!err.contains(secret), "{err}");
    }
    *lock(&issuer.token) = Some((503, json!({})));
    assert!(matches!(
        rp.exchange(
            Origin::Web,
            "ever_id",
            "code-1",
            &q["state"],
            &auth.state_cookie
        )
        .await,
        Err(AuthError::OidcUnavailable(_))
    ));
}

#[test]
fn return_paths_stay_on_this_origin() {
    for (raw, want) in [
        (Some("/console"), "/console"),
        (Some("/start/abc?x=1#y"), "/start/abc?x=1#y"),
        (Some("//evil.example"), "/hello"),
        (Some("/\\evil.example"), "/hello"),
        (Some("https://evil.example"), "/hello"),
        (Some("javascript:alert(1)"), "/hello"),
        (Some("/a\nb"), "/hello"),
        (Some(""), "/hello"),
        (None, "/hello"),
    ] {
        assert_eq!(safe_return_path(raw, DEFAULT_RETURN), want, "{raw:?}");
    }
}

/// RS256 (Rauthy's default): a token signed once with a throwaway 2048-bit key.
const RS256_N: &str = "zC4R1VMTif6WUG4CwrO7ngbfChKPrapF-02jT42bTApuo4Q0XTrMc8B2Au4flI0OkicDV6C1rA3LuHQZMub7T7dCTiC8DWobh9Qf4Faow40z0F-qucUSDpIWvFRBrBsIp5mZ4QS8fv0tVbr8hhX2_CJJXYRxKc4skCzmfmyQClzhFwSHRRPkSSoz4CzhV4UnM7kbh_T62HLalWDhMxHQ9ftOAB4tWwPzdyW_LdQOLbBriMBxPEyDqKEe8kJe0GQ7Ej_lopUWWOoBj2UmL-mLGVDc1d1aEkvIxJj7uMpU4_iEwKVSMzQ7pA7X0pnLpf3jLst8l0p_oPKP2MP9kS_UxQ";
const RS256_TOKEN: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6InJzYS10ZXN0LTEiLCJ0eXAiOiJKV1QifQ.eyJpc3MiOiJodHRwczovL2lkLmV4YW1wbGUiLCJzdWIiOiJyc2Etc3ViamVjdCIsImF1ZCI6ImV2ZXItb3BzLXdlYiIsImV4cCI6NDEwMjQ0NDgwMCwiaWF0IjoxNzY3MjI1NjAwLCJub25jZSI6Im4tcnMyNTYifQ.kk-5Why-N_667laVpScgvVmXfeQYmZNOGtjNJG-UEvzq1iMEggQ-YMqJspMsqmDdq-nCYiw7BsLDus6amq25JqxqeED0ExH68iYUEDj1lCJQLDl0tPneqjPbo3iWoWBjwWrDeZSvhNUPuQoiG-iWxPGHDtceFbY2aNF17pATRJrZAeRjHXjqwnicLykKruedqlshUEqV2dQxIl0BZhP75t7Ttu0w8vuELqVZoWnbpEYh08spMYI_hqR9qGCfqsRl7-omn-8hyvsDEes4-XFkIBtrHO2MdJjdQNWoBk6nQ6zxbTvrMNughr03ueZrb45pT6pZaow18CCNLzb68NbSjw";

#[test]
fn rs256_verifies_and_a_changed_payload_does_not() {
    let jwks: Jwks = ok(serde_json::from_value(json!({ "keys": [
        { "kty": "RSA", "kid": "rsa-test-1", "use": "sig", "alg": "RS256", "n": RS256_N, "e": "AQAB" }
    ] })));
    let claims = ok(verify_jws(RS256_TOKEN, &jwks));
    assert_eq!(claims["sub"], "rsa-subject");
    assert!(check_claims(&claims, ISS, "ever-ops-web", "n-rs256", 1_767_225_700).is_ok());
    let mut parts: Vec<String> = RS256_TOKEN.split('.').map(str::to_owned).collect();
    let mut forged = claims.clone();
    forged["sub"] = json!("someone-else");
    parts[1] = URL_SAFE_NO_PAD.encode(forged.to_string());
    assert_eq!(
        verify_jws(&parts.join("."), &jwks),
        Err(JwsError::Bad("the ID token's signature does not verify"))
    );
    // another kid → the JWKS is refetched, not the token accepted
    let other: Jwks = ok(serde_json::from_value(json!({ "keys": [
        { "kty": "RSA", "kid": "rsa-test-2", "n": RS256_N, "e": "AQAB" }
    ] })));
    assert_eq!(verify_jws(RS256_TOKEN, &other), Err(JwsError::UnknownKey));
}

/// ES256 on P-256: what ZITADEL (Ever ID) signs ID tokens with by default (its web keys are EC P-256).
#[test]
fn es256_verifies_and_a_changed_payload_or_another_curve_does_not() {
    let rng = ring::rand::SystemRandom::new();
    let alg = &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING;
    let pkcs8 = ok(ring::signature::EcdsaKeyPair::generate_pkcs8(alg, &rng));
    let kp = ok(ring::signature::EcdsaKeyPair::from_pkcs8(
        alg,
        pkcs8.as_ref(),
        &rng,
    ));
    let point = kp.public_key().as_ref().to_vec(); // 04 || x || y
    assert_eq!(point.len(), 65);
    let jwk = |crv: &str| {
        json!({
            "kty": "EC", "crv": crv, "use": "sig", "alg": "ES256", "kid": "ec-test-1",
            "x": URL_SAFE_NO_PAD.encode(&point[1..33]), "y": URL_SAFE_NO_PAD.encode(&point[33..]),
        })
    };
    let jwks: Jwks = ok(serde_json::from_value(json!({ "keys": [jwk("P-256")] })));
    let sign = |claims: &Value| {
        let message = format!(
            "{}.{}",
            URL_SAFE_NO_PAD
                .encode(json!({ "alg": "ES256", "kid": "ec-test-1", "typ": "JWT" }).to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let sig = ok(kp.sign(&rng, message.as_bytes()));
        format!("{message}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()))
    };
    let good = json!({
        "iss": ISS, "sub": "ec-subject", "aud": ["ever-ops-web", "project-1"], "azp": "ever-ops-web",
        "exp": 4_102_444_800_i64, "iat": 1_767_225_600_i64, "nonce": "n-es256",
    });
    let token = sign(&good);
    let claims = ok(verify_jws(&token, &jwks));
    assert_eq!(claims["sub"], "ec-subject");
    assert!(check_claims(&claims, ISS, "ever-ops-web", "n-es256", 1_767_225_700).is_ok());
    // a changed payload under the same signature
    let mut parts: Vec<String> = token.split('.').map(str::to_owned).collect();
    let mut forged = good.clone();
    forged["sub"] = json!("someone-else");
    parts[1] = URL_SAFE_NO_PAD.encode(forged.to_string());
    assert_eq!(
        verify_jws(&parts.join("."), &jwks),
        Err(JwsError::Bad("the ID token's signature does not verify"))
    );
    // only P-256 keys are candidates for ES256
    let p384: Jwks = ok(serde_json::from_value(json!({ "keys": [jwk("P-384")] })));
    assert_eq!(verify_jws(&token, &p384), Err(JwsError::UnknownKey));
}
