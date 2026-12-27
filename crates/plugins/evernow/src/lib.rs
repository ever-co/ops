// SPDX-License-Identifier: Apache-2.0
//! The Ever Now plugin: Ever Ops's client of Ever Now's **seller-workspace API** (Ever Now spec
//! 034, `/v1/seller-workspace`), as "List on Ever Now" uses it (integrations-spec §1.4–§1.5).
//!
//! One [`EverNowHttp`] per workspace credential (`ever_now_ws_…`): the provider's workspace on hosted Ever Ops,
//! the instance's own workspace on a self-hosted one. Answers map onto the contract's errors:
//! a 4xx with a problem body is [`EverNowError::Refused`] (never retried as is), a 5xx / 429 / transport
//! failure is [`EverNowError::Unavailable`] (retried with backoff by the worker).
//!
//! Until that API is live, CI and the local stack point this client at `ever-now-fake`
//! (`crates/plugins/evernow-fake`, the same paths and bodies).

use std::time::Duration;

use async_trait::async_trait;
use ever_ops_evernow_api::events::{EventPage, SoldSlot};
use ever_ops_evernow_api::{
    Account, AccountPatch, AccountRef, EverNowError, Listing, NewAccount, NewWebhook, Profile,
    SellerWorkspace, SellerWorkspaceApi, StoredProfile, UsageAck, UsageReport, Webhook, Workspace,
};
use reqwest::{Method, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// A seller-workspace client for one workspace credential.
#[derive(Clone)]
pub struct EverNowHttp {
    base: String,
    credential: String,
    http: reqwest::Client,
}

impl std::fmt::Debug for EverNowHttp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never the credential
        f.debug_struct("EverNowHttp")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl EverNowHttp {
    /// A client for `base` (`https://now.ever.co`, `EVER_OPS_EVER_NOW_URL`) acting with `credential`.
    ///
    /// # Errors
    /// [`EverNowError::Unavailable`] when the HTTP client cannot be built.
    pub fn new(base: &str, credential: &str) -> Result<Self, EverNowError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(5))
            .user_agent(concat!("ever-ops/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| EverNowError::Unavailable(e.to_string()))?;
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            credential: credential.to_owned(),
            http,
        })
    }

    async fn call<T: DeserializeOwned, B: Serialize + Sync>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<T, EverNowError> {
        let url = format!("{}/v1/seller-workspace{path}", self.base);
        let mut req = self
            .http
            .request(method, &url)
            .bearer_auth(&self.credential)
            .header("accept", "application/json");
        if let Some(b) = body {
            req = req.json(b);
        }
        let res = req
            .send()
            .await
            .map_err(|e| EverNowError::Unavailable(format!("{path}: {e}")))?;
        let status = res.status();
        if res.content_length().is_some_and(|n| n > MAX_ANSWER_BYTES) {
            return Err(EverNowError::Unavailable(format!(
                "{path}: the answer is larger than {MAX_ANSWER_BYTES} bytes"
            )));
        }
        let bytes = res
            .bytes()
            .await
            .map_err(|e| EverNowError::Unavailable(format!("{path}: {e}")))?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_ANSWER_BYTES {
            return Err(EverNowError::Unavailable(format!(
                "{path}: the answer is larger than {MAX_ANSWER_BYTES} bytes"
            )));
        }
        if status.is_success() {
            return serde_json::from_slice(&bytes)
                .map_err(|e| EverNowError::Unavailable(format!("{path}: unreadable answer: {e}")));
        }
        if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
            return Err(EverNowError::Unavailable(format!("{path}: {status}")));
        }
        let (code, detail) = refusal(&bytes);
        Err(EverNowError::Refused {
            status: status.as_u16(),
            code,
            detail,
        })
    }
}

/// Reads `GET /v1/seller-workspace`. Ever Now answers `{workspace: {id, name, …}, accounts, payees: […],
/// caller: {kind, scopes: […]}}`; `ever-now-fake` (the integrations-spec shape) answers the same
/// facts flat. Both are read; `None` when neither names a workspace id.
fn workspace_of(v: &serde_json::Value) -> Option<Workspace> {
    let text = |v: &serde_json::Value| v.as_str().map(ToOwned::to_owned);
    let ws = if v["workspace"].is_object() {
        &v["workspace"]
    } else {
        v
    };
    let scopes = if v["caller"]["scopes"].is_array() {
        &v["caller"]["scopes"]
    } else {
        &v["scopes"]
    };
    let payees = v["payees"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|p| {
                    Some(ever_ops_evernow_api::Payee {
                        id: text(&p["id"])?,
                        label: text(&p["label"])
                            .or_else(|| text(&p["name"]))
                            .unwrap_or_default(),
                        kind: text(&p["kind"]).unwrap_or_else(|| "own".to_owned()),
                        kyc: text(&p["kyc"])
                            .or_else(|| text(&p["status"]))
                            .unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Workspace {
        id: text(&ws["id"])?,
        name: text(&ws["name"]).unwrap_or_default(),
        accounts: v["accounts"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or_default(),
        payees,
        scopes: scopes
            .as_array()
            .map(|a| a.iter().filter_map(text).collect())
            .unwrap_or_default(),
    })
}

/// The largest answer read from Ever Now (a page of 200 events is far below it).
const MAX_ANSWER_BYTES: u64 = 8 * 1024 * 1024;

/// An id that goes into a request path (an account, an endpoint): Ever Now's ids are letters, digits, `_` and
/// `-`. Anything else is refused here, so no id ever reaches another route.
fn path_id(what: &str, id: &str) -> Result<(), EverNowError> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(EverNowError::Refused {
            status: 422,
            code: "invalid_id".to_owned(),
            detail: format!("the {what} id is not an Ever Now id"),
        })
    }
}

/// The `(code, detail)` of a refusal. Ever Now answers plain text, `"<code>: <sentence>"` (some `422` bodies
/// are a bare sentence); `ever-now-fake` answers a problem document. Both are read, and neither part is ever
/// longer than a log line (the text ends up in problems, in the CLI's output and in logs).
fn refusal(body: &[u8]) -> (String, String) {
    let (code, detail) = refusal_parts(body);
    (
        code.chars().take(64).collect(),
        detail.chars().take(300).collect(),
    )
}

fn refusal_parts(body: &[u8]) -> (String, String) {
    if let Ok(problem) = serde_json::from_slice::<serde_json::Value>(body)
        && let Some(code) = problem["code"].as_str()
    {
        return (
            code.to_owned(),
            problem["detail"].as_str().unwrap_or_default().to_owned(),
        );
    }
    let text = String::from_utf8_lossy(body);
    let text = text.trim();
    match text.split_once(": ") {
        Some((code, detail))
            if !code.is_empty()
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') =>
        {
            (code.to_owned(), detail.to_owned())
        }
        // a bare sentence: never longer than a log line
        _ => (
            "refused".to_owned(),
            text.chars().take(300).collect::<String>(),
        ),
    }
}

#[async_trait]
impl SellerWorkspaceApi for EverNowHttp {
    async fn workspace(&self) -> Result<Workspace, EverNowError> {
        let v: serde_json::Value = self.call::<_, ()>(Method::GET, "", None).await?;
        workspace_of(&v).ok_or_else(|| {
            EverNowError::Unavailable("the workspace overview names no workspace id".to_owned())
        })
    }

    async fn create_account(&self, account: &NewAccount) -> Result<Account, EverNowError> {
        self.call(Method::POST, "/accounts", Some(account)).await
    }

    async fn account(&self, id: &str) -> Result<Account, EverNowError> {
        self.call::<_, ()>(Method::GET, &format!("/accounts/{id}"), None)
            .await
    }

    async fn accounts(&self) -> Result<Vec<AccountRef>, EverNowError> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        // 1,000 accounts per workspace is Ever Now's limit: twenty pages of 200 hold four times that
        for _ in 0..20 {
            let path = match &cursor {
                Some(c) => format!("/accounts?limit=200&cursor={c}"),
                None => "/accounts?limit=200".to_owned(),
            };
            let page: serde_json::Value = self.call::<_, ()>(Method::GET, &path, None).await?;
            let list = if page["accounts"].is_array() {
                &page["accounts"]
            } else {
                &page["items"]
            };
            let accounts: Vec<AccountRef> = serde_json::from_value(list.clone()).map_err(|e| {
                EverNowError::Unavailable(format!("/accounts: unreadable answer: {e}"))
            })?;
            out.extend(accounts);
            cursor = page["next_cursor"]
                .as_str()
                .filter(|c| c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
                .map(ToOwned::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }

    async fn put_profile(
        &self,
        id: &str,
        profile: &Profile,
    ) -> Result<StoredProfile, EverNowError> {
        self.call(
            Method::PUT,
            &format!("/accounts/{id}/profile"),
            Some(profile),
        )
        .await
    }

    async fn patch_account(&self, id: &str, patch: &AccountPatch) -> Result<Account, EverNowError> {
        self.call(Method::PATCH, &format!("/accounts/{id}"), Some(patch))
            .await
    }

    async fn listing(&self, id: &str) -> Result<Listing, EverNowError> {
        self.call::<_, ()>(Method::GET, &format!("/accounts/{id}/listing"), None)
            .await
    }

    async fn listed(
        &self,
        id: &str,
    ) -> Result<ever_ops_evernow_api::listed::ListedFacts, EverNowError> {
        use ever_ops_evernow_api::listed::ListedFacts;
        path_id("account", id)?;
        let body: serde_json::Value = self
            .call::<_, ()>(Method::GET, &format!("/accounts/{id}/listing"), None)
            .await?;
        // Ever Now's shape first; the integrations-spec one (what `ever-now-fake` answers) is read into
        // the same facts
        if let Some(facts) = ListedFacts::from_api(&body) {
            return Ok(facts);
        }
        serde_json::from_value::<Listing>(body)
            .map(|l| ListedFacts::from_spec_listing(&l))
            .map_err(|e| {
                EverNowError::Unavailable(format!("/accounts/{id}/listing: unreadable answer: {e}"))
            })
    }

    async fn register_webhook(&self, webhook: &NewWebhook) -> Result<Webhook, EverNowError> {
        self.call(Method::POST, "/webhooks", Some(webhook)).await
    }

    async fn disable_webhook(&self, id: &str) -> Result<(), EverNowError> {
        path_id("webhook", id)?;
        self.call::<serde_json::Value, ()>(Method::POST, &format!("/webhooks/{id}/disable"), None)
            .await
            .map(|_| ())
    }

    async fn webhooks(&self) -> Result<Vec<ever_ops_evernow_api::WebhookEndpoint>, EverNowError> {
        let body: serde_json::Value = self.call::<_, ()>(Method::GET, "/webhooks", None).await?;
        // Ever Now answers `{endpoints: […]}`; a bare list is read too
        let list = if body["endpoints"].is_array() {
            body["endpoints"].clone()
        } else {
            body
        };
        serde_json::from_value(list)
            .map_err(|e| EverNowError::Unavailable(format!("/webhooks: unreadable answer: {e}")))
    }

    async fn events(&self, after: Option<&str>, limit: u32) -> Result<EventPage, EverNowError> {
        // a cursor is an event id (a ULID): nothing in it needs escaping, and anything else is refused here
        if after.is_some_and(|a| !a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) {
            return Err(EverNowError::Refused {
                status: 422,
                code: "invalid_cursor".to_owned(),
                detail: "the cursor is not an event id".to_owned(),
            });
        }
        let limit = limit.clamp(1, 200);
        let path = match after {
            Some(a) => format!("/events?after={a}&limit={limit}"),
            None => format!("/events?limit={limit}"),
        };
        self.call::<_, ()>(Method::GET, &path, None).await
    }

    async fn slot(&self, id: &str) -> Result<SoldSlot, EverNowError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(EverNowError::Refused {
                status: 404,
                code: "slot_not_found".to_owned(),
                detail: "not a slot id".to_owned(),
            });
        }
        self.call::<_, ()>(Method::GET, &format!("/slots/{id}"), None)
            .await
    }
}

/// The usage-report API: one day of used minutes against a sold slot's pool. A report the pool
/// cannot hold, or one for a slot the workspace does not own, is [`EverNowError::Rejected`] (never retried
/// as is); a stale revision is [`EverNowError::Refused`]. Minutes only: no price ever leaves Ever Ops.
#[async_trait]
impl SellerWorkspace for EverNowHttp {
    async fn post_usage_report(&self, report: UsageReport) -> Result<UsageAck, EverNowError> {
        #[derive(serde::Deserialize)]
        struct Ack {
            report_id: String,
            #[serde(default)]
            duplicate: bool,
        }
        match self
            .call::<Ack, _>(Method::POST, "/usage-reports", Some(&report))
            .await
        {
            Ok(a) => Ok(UsageAck {
                report_id: a.report_id,
                duplicate: a.duplicate,
            }),
            Err(EverNowError::Refused { code, detail, .. })
                if code == "pool_exceeded" || code == "not_found" =>
            {
                Err(EverNowError::Rejected(format!("{code}: {detail}")))
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{refusal, workspace_of};

    #[test]
    fn the_overview_is_read_in_ever_nows_shape_and_in_the_fakes() {
        let real = serde_json::json!({
            "workspace": { "id": "01WS", "name": "Sample Agency", "platform_entity": "ever", "suspended": false },
            "accounts": 5,
            "limits": { "accounts": 1000 },
            "payees": [{ "id": "pay_1", "name": "Sample Agency Ltd", "status": "verified" }],
            "caller": { "kind": "credential", "name": "ops", "scopes": ["events.read", "payouts.read"] }
        });
        let ws = workspace_of(&real);
        assert_eq!(
            ws.as_ref()
                .map(|w| (w.id.as_str(), w.name.as_str(), w.accounts)),
            Some(("01WS", "Sample Agency", 5))
        );
        assert_eq!(
            ws.as_ref().map(|w| w.scopes.clone()),
            Some(vec!["events.read".to_owned(), "payouts.read".to_owned()])
        );
        assert_eq!(
            ws.map(|w| (w.payees[0].kind.clone(), w.payees[0].label.clone())),
            Some(("own".to_owned(), "Sample Agency Ltd".to_owned()))
        );
        let fake = serde_json::json!({ "id": "ws_1", "name": "Fake", "accounts": 0,
            "payees": [{ "id": "p", "label": "Ever Ops", "kind": "seller_of_record", "kyc": "verified" }],
            "scopes": ["webhooks.write"] });
        assert_eq!(
            workspace_of(&fake).map(|w| (w.id, w.payees[0].kind.clone(), w.scopes)),
            Some((
                "ws_1".to_owned(),
                "seller_of_record".to_owned(),
                vec!["webhooks.write".to_owned()]
            ))
        );
        assert!(workspace_of(&serde_json::json!({ "accounts": 1 })).is_none());
    }

    #[test]
    fn a_refusal_is_read_from_ever_nows_text_and_from_a_problem_document() {
        assert_eq!(
            refusal(b"missing_scope: the credential lacks webhooks.write"),
            (
                "missing_scope".to_owned(),
                "the credential lacks webhooks.write".to_owned()
            )
        );
        assert_eq!(
            refusal(br#"{"code":"handle_taken","detail":"taken"}"#),
            ("handle_taken".to_owned(), "taken".to_owned())
        );
        // a bare sentence (some 422s) and a sentence with a colon are not mistaken for a code
        assert_eq!(refusal(b"no database").0, "refused");
        assert_eq!(refusal(b"Note: try again").0, "refused");
    }
}
