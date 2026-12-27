// SPDX-License-Identifier: Apache-2.0
//! The relying party's HTTP client ([`ever_ops_auth::oidc::OidcHttp`]): discovery, JWKS, token and
//! userinfo calls with `reqwest` — no redirects followed, 10-second timeouts, answers over 1 MiB refused.
//! The only third-party call a request makes for sign-in (api-spec §0.1: "OIDC token exchange").

use std::time::Duration;

use axum::http::header;
use ever_ops_auth::oidc::{HttpReply, OidcHttp};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY: usize = 1 << 20;

/// `reqwest` behind [`OidcHttp`].
#[derive(Debug, Clone)]
pub(crate) struct ReqwestOidc(reqwest::Client);

impl ReqwestOidc {
    pub(crate) fn new() -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .connect_timeout(TIMEOUT)
            .user_agent(concat!("Ever-Ops-OIDC/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        Self(client)
    }
}

async fn read(res: reqwest::Response) -> Result<HttpReply, String> {
    if res.content_length().is_some_and(|n| n > MAX_BODY as u64) {
        return Err("the answer is too large".to_owned());
    }
    let status = res.status().as_u16();
    let body = res.bytes().await.map_err(|e| e.to_string())?;
    if body.len() > MAX_BODY {
        return Err("the answer is too large".to_owned());
    }
    Ok(HttpReply {
        status,
        body: body.to_vec(),
    })
}

impl OidcHttp for ReqwestOidc {
    async fn get(&self, url: &str, bearer: Option<&str>) -> Result<HttpReply, String> {
        let mut req = self.0.get(url).header(header::ACCEPT, "application/json");
        if let Some(token) = bearer {
            req = req.bearer_auth(token);
        }
        read(req.send().await.map_err(|e| e.to_string())?).await
    }

    async fn post_form(
        &self,
        url: &str,
        authorization: &str,
        form: &[(&str, &str)],
    ) -> Result<HttpReply, String> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        let res = self
            .0
            .post(url)
            .header(header::AUTHORIZATION, authorization)
            .header(header::ACCEPT, "application/json")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        read(res).await
    }
}
