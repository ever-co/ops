// SPDX-License-Identifier: Apache-2.0
//! The OIDC relying party: authorization code + PKCE S256 against every configured issuer —
//! Ever ID (ZITADEL), Rauthy or a self-hosted instance's own IdP — one code path for
//! all of them ([`crate::issuers`] is the switch).
//!
//! The web servers own every cookie (the API never sets one, architecture §12 P2), so a sign-in is two
//! browser hops on the origin's own server and two API calls behind it:
//!
//! 1. `GET <origin>/v1/auth/oidc/<id>/start` → [`RelyingParty::authorize`]: a fresh `state`, `nonce` and
//!    PKCE verifier, sealed together with the origin, the issuer id, the return path and an expiry
//!    (10 minutes) into one opaque value. The web server keeps that value in an HttpOnly cookie and
//!    redirects to the issuer's authorization endpoint (`code_challenge_method=S256`).
//! 2. `GET <origin>/v1/auth/oidc/<id>/callback?code&state` → [`RelyingParty::exchange`]: the sealed value
//!    opens only with this issuer's key, for this origin and issuer id (so a code obtained through one
//!    issuer is refused at the other's callback), `state` is compared in constant time, the code is
//!    redeemed at the token endpoint with `client_secret_basic` and the verifier, and the **ID token is
//!    verified**: signature against the issuer's JWKS (alg allow-list RS256 / ES256 / EdDSA, never `none` or an
//!    HMAC), `iss` pinned to the discovered issuer (which must be the configured URL), `aud` holding the
//!    client id (`azp`, when present, equal to it), `exp`, `iat`, and `nonce`. E-mail claims missing from
//!    the ID token are read from the userinfo endpoint (same `sub` required). An unverified or absent
//!    e-mail is refused. [`crate::sign_in_federated`] then binds `(issuer url, sub)` to a user and opens
//!    the session.
//!
//! The state-sealing key is derived from the issuer's client secret (HMAC-SHA256), so no extra secret
//! is configured and a rotated client secret simply expires the attempts in flight. Tokens, codes,
//! verifiers and secrets never appear in errors or logs.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::issuers::{OidcIssuer, SignInMethods};
use crate::sealed::{SealKey, Sealed};
use crate::{AuthError, Origin};

/// A sign-in attempt lives this long between start and callback.
pub const STATE_TTL_SECS: i64 = 600;
/// The scopes asked for (Ever ID's clients release `email`, `email_verified` and `name` with them).
pub const SCOPES: &str = "openid email profile";
/// Clock skew tolerated on `exp` / `iat`.
const LEEWAY_SECS: i64 = 60;
/// Discovery and JWKS are fetched again after this long.
const META_TTL: Duration = Duration::from_secs(3600);
/// An unknown `kid` refetches the JWKS at most this often.
const JWKS_REFRESH_FLOOR: Duration = Duration::from_secs(60);
/// The callback path segment after the issuer id.
pub const CALLBACK_PATH: &str = "callback";

/// One HTTP answer.
#[derive(Debug, Clone)]
pub struct HttpReply {
    /// Status code.
    pub status: u16,
    /// Body (capped by the transport).
    pub body: Vec<u8>,
}

/// The HTTP calls the relying party makes (discovery, JWKS, token, userinfo). The API implements it
/// with `reqwest` (no redirects, short timeouts); tests use a fake issuer.
pub trait OidcHttp: Send + Sync {
    /// `GET url` (`Authorization: Bearer <bearer>` when given).
    fn get(
        &self,
        url: &str,
        bearer: Option<&str>,
    ) -> impl Future<Output = Result<HttpReply, String>> + Send;

    /// `POST url` with an `application/x-www-form-urlencoded` body and this `Authorization` header.
    fn post_form(
        &self,
        url: &str,
        authorization: &str,
        form: &[(&str, &str)],
    ) -> impl Future<Output = Result<HttpReply, String>> + Send;
}

/// Where to send the browser, and the opaque value its server keeps in the state cookie.
#[derive(Debug, Clone)]
pub struct Authorization {
    /// The issuer's authorization URL with every parameter.
    pub url: String,
    /// The sealed attempt (cookie value; opaque, URL-safe).
    pub state_cookie: String,
    /// Cookie lifetime in seconds.
    pub max_age_s: i64,
}

/// What a verified ID token (plus userinfo) says about the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    /// The issuer id (`ever_id` | `rauthy`).
    pub issuer_id: String,
    /// The exact `iss` claim.
    pub issuer_url: String,
    /// The `sub` claim.
    pub subject: String,
    /// The verified e-mail address, normalised.
    pub email: String,
    /// The display name, when the issuer gave one.
    pub name: Option<String>,
    /// The `amr` claim (authentication methods), possibly empty.
    pub amr: Vec<String>,
    /// The `auth_time` claim, never in the future.
    pub auth_time: Option<OffsetDateTime>,
}

/// The sealed attempt (cookie content once opened).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Pending {
    /// Format version.
    v: u8,
    /// Issuer id.
    iss: String,
    /// Origin (`web` | `admin`).
    o: String,
    /// `state`.
    s: String,
    /// `nonce`.
    n: String,
    /// PKCE code verifier.
    cv: String,
    /// Same-origin path to return to.
    r: String,
    /// Expiry (unix seconds).
    exp: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    #[serde(default)]
    userinfo_endpoint: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Jwks {
    #[serde(default)]
    keys: Vec<Jwk>,
}

#[derive(Debug, Clone, Deserialize)]
struct Jwk {
    kty: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(default, rename = "use")]
    use_: Option<String>,
    #[serde(default)]
    alg: Option<String>,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
    #[serde(default)]
    crv: Option<String>,
    #[serde(default)]
    x: Option<String>,
    #[serde(default)]
    y: Option<String>,
}

#[derive(Debug, Deserialize)]
struct JwsHeader {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(default)]
    crit: Option<Value>,
}

#[derive(Debug)]
struct IssuerMeta {
    discovery: Discovery,
    jwks: Jwks,
    fetched: Instant,
    /// Fetched because a token named an unknown key: the next forced fetch waits for the floor.
    forced: bool,
}

/// The relying party for every configured issuer of both origins.
pub struct RelyingParty<H> {
    http: H,
    methods: SignInMethods,
    web_base: String,
    admin_base: String,
    cache: Mutex<HashMap<String, Arc<IssuerMeta>>>,
}

impl<H> std::fmt::Debug for RelyingParty<H> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelyingParty")
            .field("methods", &self.methods)
            .field("web_base", &self.web_base)
            .field("admin_base", &self.admin_base)
            .finish_non_exhaustive()
    }
}

/// A same-origin path to come back to: `/…`, never `//host`, `/\host`, a scheme, a backslash or a
/// control character; anything else becomes `fallback`.
#[must_use]
pub fn safe_return_path(raw: Option<&str>, fallback: &str) -> String {
    match raw {
        Some(p)
            if p.starts_with('/')
                && !p.starts_with("//")
                && !p.contains('\\')
                && !p.chars().any(char::is_control)
                && p.len() <= 512 =>
        {
            p.to_owned()
        }
        _ => fallback.to_owned(),
    }
}

/// Where a signed-in person lands when no return path was given.
pub const DEFAULT_RETURN: &str = "/hello";

fn random_b64(bytes: usize) -> String {
    let mut buf = vec![0_u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

/// The S256 code challenge of a verifier (RFC 7636 §4.2).
#[must_use]
pub fn code_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0_u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The state-sealing key of one client: HMAC-SHA256(client secret, label).
fn state_key(issuer: &OidcIssuer) -> Result<SealKey, AuthError> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(issuer.client_secret.expose().as_bytes())
        .map_err(|_| AuthError::OidcState)?;
    mac.update(b"ever-ops/oidc-state/v1");
    let mut key = [0_u8; 32];
    key.copy_from_slice(&mac.finalize().into_bytes());
    Ok(SealKey::from_bytes(key))
}

fn state_aad(origin: Origin, issuer_id: &str) -> Vec<u8> {
    format!("ever-ops/oidc-state|{}|{issuer_id}", origin.as_db()).into_bytes()
}

/// `Basic base64(urlencode(id):urlencode(secret))` (RFC 6749 §2.3.1).
fn basic_auth(client_id: &str, secret: &str) -> String {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    format!(
        "Basic {}",
        STANDARD.encode(format!("{}:{}", enc(client_id), enc(secret)))
    )
}

fn unavailable(what: impl Into<String>) -> AuthError {
    AuthError::OidcUnavailable(what.into())
}

fn rejected(what: impl Into<String>) -> AuthError {
    AuthError::OidcRejected(what.into())
}

impl<H: OidcHttp> RelyingParty<H> {
    /// A relying party for `methods`; callbacks are `<web_base | admin_base>/v1/auth/oidc/<id>/callback`.
    pub fn new(http: H, methods: SignInMethods, web_base: &str, admin_base: &str) -> Self {
        Self {
            http,
            methods,
            web_base: web_base.trim_end_matches('/').to_owned(),
            admin_base: admin_base.trim_end_matches('/').to_owned(),
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// The configured sign-in methods.
    pub fn methods(&self) -> &SignInMethods {
        &self.methods
    }

    /// The redirect URI registered for `issuer_id` on `origin` (the web server serves it).
    pub fn redirect_uri(&self, origin: Origin, issuer_id: &str) -> String {
        let base = match origin {
            Origin::Web => &self.web_base,
            Origin::Admin => &self.admin_base,
        };
        format!("{base}/v1/auth/oidc/{issuer_id}/{CALLBACK_PATH}")
    }

    fn issuer(&self, origin: Origin, issuer_id: &str) -> Result<&OidcIssuer, AuthError> {
        self.methods
            .issuer(origin, issuer_id)
            .ok_or_else(|| AuthError::OidcIssuerUnknown(issuer_id.to_owned()))
    }

    /// Starts a sign-in with `issuer_id` on `origin`: the authorization URL and the sealed attempt.
    /// `force_login` asks the issuer to authenticate the person again (`prompt=login`); staff sign-in
    /// always does (admin-spec §2.1: no silent SSO into admin).
    pub async fn authorize(
        &self,
        origin: Origin,
        issuer_id: &str,
        return_to: Option<&str>,
        force_login: bool,
    ) -> Result<Authorization, AuthError> {
        let issuer = self.issuer(origin, issuer_id)?;
        let meta = self.meta(issuer, false).await?;
        let pending = Pending {
            v: 1,
            iss: issuer.id.clone(),
            o: origin.as_db().to_owned(),
            s: random_b64(32),
            n: random_b64(32),
            cv: random_b64(32),
            r: safe_return_path(return_to, DEFAULT_RETURN),
            exp: OffsetDateTime::now_utc().unix_timestamp() + STATE_TTL_SECS,
        };
        let mut url = url::Url::parse(&meta.discovery.authorization_endpoint)
            .map_err(|_| unavailable("the authorization endpoint is not a URL"))?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("response_type", "code")
                .append_pair("client_id", &issuer.client_id)
                .append_pair("redirect_uri", &self.redirect_uri(origin, &issuer.id))
                .append_pair("scope", SCOPES)
                .append_pair("state", &pending.s)
                .append_pair("nonce", &pending.n)
                .append_pair("code_challenge", &code_challenge(&pending.cv))
                .append_pair("code_challenge_method", "S256");
            if force_login || origin == Origin::Admin {
                q.append_pair("prompt", "login");
            }
        }
        let plain = serde_json::to_vec(&pending).map_err(|_| AuthError::OidcState)?;
        let sealed = state_key(issuer)?
            .seal(&state_aad(origin, &issuer.id), &plain)
            .map_err(|_| AuthError::OidcState)?;
        Ok(Authorization {
            url: url.into(),
            state_cookie: format!("{}.{}", sealed.nonce, sealed.ct),
            max_age_s: STATE_TTL_SECS,
        })
    }

    /// Opens the sealed attempt and checks it belongs to this issuer, origin and `state`.
    fn open_state(
        issuer: &OidcIssuer,
        origin: Origin,
        state_cookie: &str,
        state: &str,
    ) -> Result<Pending, AuthError> {
        let (nonce, ct) = state_cookie
            .trim()
            .split_once('.')
            .ok_or(AuthError::OidcState)?;
        let sealed = Sealed {
            ct: ct.to_owned(),
            nonce: nonce.to_owned(),
        };
        let plain = state_key(issuer)?
            .open(&state_aad(origin, &issuer.id), &sealed)
            .map_err(|_| AuthError::OidcState)?;
        let pending: Pending = serde_json::from_slice(&plain).map_err(|_| AuthError::OidcState)?;
        let fresh = pending.exp > OffsetDateTime::now_utc().unix_timestamp();
        if pending.v != 1
            || pending.iss != issuer.id
            || pending.o != origin.as_db()
            || !fresh
            || !ct_eq(pending.s.as_bytes(), state.as_bytes())
        {
            return Err(AuthError::OidcState);
        }
        Ok(pending)
    }

    /// Finishes a sign-in: checks the attempt, redeems `code`, verifies the ID token and the e-mail.
    /// Returns the verified identity and the same-origin path to return to.
    pub async fn exchange(
        &self,
        origin: Origin,
        issuer_id: &str,
        code: &str,
        state: &str,
        state_cookie: &str,
    ) -> Result<(VerifiedIdentity, String), AuthError> {
        let issuer = self.issuer(origin, issuer_id)?;
        let pending = Self::open_state(issuer, origin, state_cookie, state)?;
        if code.is_empty() || code.len() > 2048 {
            return Err(rejected("no authorization code"));
        }
        let meta = self.meta(issuer, false).await?;
        let redirect_uri = self.redirect_uri(origin, &issuer.id);
        let reply = self
            .http
            .post_form(
                &meta.discovery.token_endpoint,
                &basic_auth(&issuer.client_id, issuer.client_secret.expose()),
                &[
                    ("grant_type", "authorization_code"),
                    ("code", code),
                    ("redirect_uri", &redirect_uri),
                    ("code_verifier", &pending.cv),
                ],
            )
            .await
            .map_err(|e| unavailable(format!("token endpoint: {e}")))?;
        let body: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
        if !(200..300).contains(&reply.status) {
            // the OAuth error code only (`invalid_grant` …): never the description, never the code
            let code = body["error"].as_str().unwrap_or("unknown");
            let code: String = code
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .take(40)
                .collect();
            return if reply.status >= 500 {
                Err(unavailable(format!(
                    "token endpoint answered {}",
                    reply.status
                )))
            } else {
                Err(rejected(format!(
                    "token endpoint refused the code ({code})"
                )))
            };
        }
        let id_token = body["id_token"]
            .as_str()
            .ok_or_else(|| rejected("no id_token in the token answer"))?;
        let access_token = body["access_token"].as_str();

        let claims = match verify_jws(id_token, &meta.jwks) {
            Err(JwsError::UnknownKey) => {
                let meta = self.meta(issuer, true).await?;
                verify_jws(id_token, &meta.jwks).map_err(JwsError::into_auth)?
            }
            other => other.map_err(JwsError::into_auth)?,
        };
        let now = OffsetDateTime::now_utc().unix_timestamp();
        check_claims(
            &claims,
            &meta.discovery.issuer,
            &issuer.client_id,
            &pending.n,
            now,
        )?;
        let subject = claims["sub"].as_str().unwrap_or_default().to_owned();

        // e-mail claims: the ID token, else userinfo (same subject)
        let profile = self
            .with_userinfo(&claims, &subject, &meta, access_token)
            .await?;
        let verified = match &profile["email_verified"] {
            Value::Bool(b) => *b,
            Value::String(s) => s == "true",
            _ => false,
        };
        let email = profile["email"].as_str().unwrap_or_default();
        if !verified || email.is_empty() {
            return Err(AuthError::EmailUnverified);
        }
        let email = crate::normalise_email(email)?;
        let identity = VerifiedIdentity {
            issuer_id: issuer.id.clone(),
            issuer_url: meta.discovery.issuer.clone(),
            subject,
            email,
            name: display_name(&profile),
            amr: amr(&claims),
            auth_time: claims["auth_time"]
                .as_i64()
                .and_then(|t| OffsetDateTime::from_unix_timestamp(t.min(now)).ok()),
        };
        Ok((identity, pending.r))
    }

    /// The ID token's claims, completed from the userinfo endpoint when they lack the e-mail claims.
    async fn with_userinfo(
        &self,
        claims: &Value,
        subject: &str,
        meta: &IssuerMeta,
        access_token: Option<&str>,
    ) -> Result<Value, AuthError> {
        let mut profile = claims.clone();
        let complete = profile.get("email").is_some() && profile.get("email_verified").is_some();
        if !complete
            && let (Some(endpoint), Some(access)) =
                (meta.discovery.userinfo_endpoint.as_deref(), access_token)
        {
            let reply = self
                .http
                .get(endpoint, Some(access))
                .await
                .map_err(|e| unavailable(format!("userinfo: {e}")))?;
            if !(200..300).contains(&reply.status) {
                return Err(unavailable(format!("userinfo answered {}", reply.status)));
            }
            let info: Value = serde_json::from_slice(&reply.body)
                .map_err(|_| unavailable("userinfo is not JSON"))?;
            if info["sub"].as_str() != Some(subject) {
                return Err(rejected("userinfo names another subject"));
            }
            for key in [
                "email",
                "email_verified",
                "name",
                "given_name",
                "family_name",
            ] {
                if profile.get(key).is_none()
                    && let Some(v) = info.get(key)
                {
                    profile[key] = v.clone();
                }
            }
        }
        Ok(profile)
    }

    /// Discovery + JWKS of `issuer`, cached for an hour. `refresh_keys` (a token named an unknown key)
    /// fetches again at once, unless the cached copy itself came from such a refresh less than a
    /// minute ago: a stream of made-up `kid`s costs the issuer one fetch a minute at most.
    async fn meta(
        &self,
        issuer: &OidcIssuer,
        refresh_keys: bool,
    ) -> Result<Arc<IssuerMeta>, AuthError> {
        if let Ok(cache) = self.cache.lock()
            && let Some(meta) = cache.get(&issuer.url)
        {
            let age = meta.fetched.elapsed();
            let refresh = refresh_keys && !(meta.forced && age < JWKS_REFRESH_FLOOR);
            if age < META_TTL && !refresh {
                return Ok(Arc::clone(meta));
            }
        }
        let discovery_url = format!("{}/.well-known/openid-configuration", issuer.url);
        let discovery: Discovery = self.get_json(&discovery_url, "discovery").await?;
        if discovery.issuer.trim_end_matches('/') != issuer.url {
            return Err(unavailable(format!(
                "discovery names issuer `{}`, configured `{}`",
                discovery.issuer, issuer.url
            )));
        }
        if issuer.url.starts_with("https://") {
            let mut endpoints = vec![
                &discovery.authorization_endpoint,
                &discovery.token_endpoint,
                &discovery.jwks_uri,
            ];
            endpoints.extend(discovery.userinfo_endpoint.as_ref());
            if endpoints.iter().any(|e| !e.starts_with("https://")) {
                return Err(unavailable("discovery names a non-https endpoint"));
            }
        }
        let jwks: Jwks = self.get_json(&discovery.jwks_uri, "jwks").await?;
        let meta = Arc::new(IssuerMeta {
            discovery,
            jwks,
            fetched: Instant::now(),
            forced: refresh_keys,
        });
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(issuer.url.clone(), Arc::clone(&meta));
        }
        Ok(meta)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        what: &str,
    ) -> Result<T, AuthError> {
        let reply = self
            .http
            .get(url, None)
            .await
            .map_err(|e| unavailable(format!("{what}: {e}")))?;
        if !(200..300).contains(&reply.status) {
            return Err(unavailable(format!("{what} answered {}", reply.status)));
        }
        serde_json::from_slice(&reply.body).map_err(|_| unavailable(format!("{what} is not valid")))
    }
}

fn display_name(profile: &Value) -> Option<String> {
    let name = profile["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let joined = || {
        let given = profile["given_name"].as_str().unwrap_or_default().trim();
        let family = profile["family_name"].as_str().unwrap_or_default().trim();
        let both = format!("{given} {family}");
        let both = both.trim();
        (!both.is_empty()).then(|| both.to_owned())
    };
    name.map(str::to_owned)
        .or_else(joined)
        .map(|n| n.chars().filter(|c| !c.is_control()).take(200).collect())
}

fn amr(claims: &Value) -> Vec<String> {
    claims["amr"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.is_empty() && s.len() <= 32)
                .take(10)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Why a JWS was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
enum JwsError {
    /// No key of the JWKS matches (`kid`, `kty`): refetch the JWKS once.
    UnknownKey,
    /// Anything else (shape, algorithm, signature).
    Bad(&'static str),
}

impl JwsError {
    fn into_auth(self) -> AuthError {
        match self {
            Self::UnknownKey => rejected("the ID token's signing key is not in the issuer's JWKS"),
            Self::Bad(why) => rejected(why),
        }
    }
}

fn b64url(part: &str) -> Result<Vec<u8>, JwsError> {
    URL_SAFE_NO_PAD
        .decode(part.trim_end_matches('='))
        .map_err(|_| JwsError::Bad("the ID token is not base64url"))
}

/// Verifies a compact JWS against `jwks` (RS256, ES256 on P-256, or EdDSA only) and returns its claims.
/// ZITADEL (Ever ID) signs with ES256 by default (its web keys are P-256), Rauthy with RS256.
fn verify_jws(token: &str, jwks: &Jwks) -> Result<Value, JwsError> {
    let mut parts = token.split('.');
    let (Some(head), Some(body), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(JwsError::Bad("the ID token is not a compact JWS"));
    };
    let header: JwsHeader = serde_json::from_slice(&b64url(head)?)
        .map_err(|_| JwsError::Bad("the ID token header is not JSON"))?;
    if header.crit.is_some() {
        return Err(JwsError::Bad("the ID token has critical header parameters"));
    }
    let kty = match header.alg.as_str() {
        "RS256" => "RSA",
        "ES256" => "EC",
        "EdDSA" => "OKP",
        _ => return Err(JwsError::Bad("the ID token's algorithm is not allowed")),
    };
    let signature = b64url(sig)?;
    let message = format!("{head}.{body}");
    let candidates: Vec<&Jwk> = jwks
        .keys
        .iter()
        .filter(|k| k.kty == kty)
        .filter(|k| k.use_.as_deref().is_none_or(|u| u == "sig"))
        .filter(|k| k.alg.as_deref().is_none_or(|a| a == header.alg))
        .filter(|k| kty != "OKP" || k.crv.as_deref() == Some("Ed25519"))
        .filter(|k| kty != "EC" || k.crv.as_deref() == Some("P-256"))
        .filter(|k| header.kid.is_none() || k.kid == header.kid)
        .collect();
    if candidates.is_empty() {
        return Err(JwsError::UnknownKey);
    }
    let verified = candidates.iter().any(|k| {
        if kty == "RSA" {
            let (Some(n), Some(e)) = (
                k.n.as_deref().and_then(|v| b64url(v).ok()),
                k.e.as_deref().and_then(|v| b64url(v).ok()),
            ) else {
                return false;
            };
            ring::signature::RsaPublicKeyComponents { n: &n, e: &e }
                .verify(
                    &ring::signature::RSA_PKCS1_2048_8192_SHA256,
                    message.as_bytes(),
                    &signature,
                )
                .is_ok()
        } else if kty == "EC" {
            // JWS ES256: the signature is r || s (64 bytes), the key the uncompressed point 04 || x || y
            let (Some(x), Some(y)) = (
                k.x.as_deref().and_then(|v| b64url(v).ok()),
                k.y.as_deref().and_then(|v| b64url(v).ok()),
            ) else {
                return false;
            };
            if x.len() != 32 || y.len() != 32 {
                return false;
            }
            let mut point = Vec::with_capacity(65);
            point.push(0x04);
            point.extend_from_slice(&x);
            point.extend_from_slice(&y);
            ring::signature::UnparsedPublicKey::new(
                &ring::signature::ECDSA_P256_SHA256_FIXED,
                &point,
            )
            .verify(message.as_bytes(), &signature)
            .is_ok()
        } else {
            let Some(x) = k.x.as_deref().and_then(|v| b64url(v).ok()) else {
                return false;
            };
            ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &x)
                .verify(message.as_bytes(), &signature)
                .is_ok()
        }
    });
    if !verified {
        return Err(JwsError::Bad("the ID token's signature does not verify"));
    }
    let claims: Value = serde_json::from_slice(&b64url(body)?)
        .map_err(|_| JwsError::Bad("the ID token is not JSON"))?;
    if !claims.is_object() {
        return Err(JwsError::Bad("the ID token is not a claims object"));
    }
    Ok(claims)
}

/// The ID token checks of OIDC Core §3.1.3.7 after the signature.
fn check_claims(
    claims: &Value,
    issuer: &str,
    client_id: &str,
    nonce: &str,
    now: i64,
) -> Result<(), AuthError> {
    if claims["iss"].as_str() != Some(issuer) {
        return Err(rejected(
            "the ID token's issuer is not the configured issuer",
        ));
    }
    let aud_ok = match &claims["aud"] {
        Value::String(a) => a == client_id,
        Value::Array(list) => list.iter().any(|a| a.as_str() == Some(client_id)),
        _ => false,
    };
    if !aud_ok {
        return Err(rejected("the ID token is not for this client"));
    }
    if let Some(azp) = claims.get("azp")
        && azp.as_str() != Some(client_id)
    {
        return Err(rejected("the ID token was issued to another party"));
    }
    if claims["exp"]
        .as_i64()
        .is_none_or(|exp| exp + LEEWAY_SECS <= now)
    {
        return Err(rejected("the ID token has expired"));
    }
    if claims["iat"]
        .as_i64()
        .is_none_or(|iat| iat > now + LEEWAY_SECS)
    {
        return Err(rejected(
            "the ID token's issue time is missing or in the future",
        ));
    }
    let token_nonce = claims["nonce"].as_str().unwrap_or_default();
    if !ct_eq(token_nonce.as_bytes(), nonce.as_bytes()) {
        return Err(rejected("the ID token's nonce does not match"));
    }
    if claims["sub"]
        .as_str()
        .is_some_and(|sub| !sub.is_empty() && sub.len() <= 255)
    {
        Ok(())
    } else {
        Err(rejected("the ID token has no usable subject"))
    }
}

#[cfg(test)]
mod tests;
