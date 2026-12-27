// SPDX-License-Identifier: Apache-2.0
//! Outbound Standard-Webhooks deliveries to customers and providers (api-spec §5.5, §5A.1, §10).
//!
//! - [`endpoints`]: an owner registers an `https` endpoint for events of its vocabulary ([`CUSTOMER_EVENTS`],
//!   [`PROVIDER_EVENTS`]) and receives its signing secret once (sealed under `EVER_OPS_CONNECTORS_KEK`).
//! - Publishing: a state change calls `ever_ops_db::events::webhook` in its own transaction — a curated, client-safe
//!   payload on the owner's webhook topic plus a `webhook.fan_out` job; nothing leaves the API.
//! - [`deliver`]: the worker fans the event out to the owner's subscribed endpoints and delivers each one with the
//!   Standard Webhooks headers (`webhook-id` = the event id on every attempt, `webhook-timestamp`,
//!   `webhook-signature: v1,<base64 HMAC-SHA256("{id}.{ts}.{body}")>`), through the [`guard`] (https, public
//!   addresses only at every attempt, pinned, 5 s, no redirects), retrying after 5 m, 30 m, 2 h, 6 h and 24 h.

pub mod deliver;
pub mod endpoints;
pub mod guard;

use std::net::SocketAddr;

/// The customer events (api-spec §5.5; every payload carries `provider`, the provider's slug).
pub const CUSTOMER_EVENTS: [&str; 9] = [
    "approval.decided",
    "approval.requested",
    "daily_report.sent",
    "diary.hour_closed",
    "engagement.gate_mode_changed",
    "hours.threshold_reached",
    "instance.state_changed",
    "task.done",
    "usage_report.sent",
];

/// The provider events (api-spec §5A.1).
pub const PROVIDER_EVENTS: [&str; 8] = [
    "catalog.changed",
    "catalog.moderated",
    "engagement.created",
    "engagement.state_changed",
    "incident.declared",
    "lead.created",
    "payout.paid",
    "trial.submitted",
];

/// The event `POST …/webhook-endpoints/{id}/test` sends to one endpoint.
pub const TEST_EVENT: &str = "webhook.test";

/// The worker job that delivers one delivery (one attempt per job).
pub const JOB_DELIVER: &str = "webhook.deliver";

/// Seconds before each retry (api-spec §5.5: 5 m, 30 m, 2 h, 6 h, 24 h); after the last one the delivery gives up.
pub const RETRY_AFTER_SECS: [i64; 5] = [300, 1_800, 7_200, 21_600, 86_400];

/// How long one attempt may take, connection included.
pub const ATTEMPT_TIMEOUT_SECS: u64 = 5;

/// Parses `EVER_OPS_WEBHOOKS_ALLOW_HOSTS` (comma-separated host names, case-insensitive).
#[must_use]
pub fn allow_hosts(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or_default()
        .split(',')
        .map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect()
}

/// One request of a delivery attempt.
#[derive(Debug, Clone)]
pub struct Outgoing<'a> {
    /// The endpoint's URL.
    pub url: &'a url::Url,
    /// Its host name (the TLS name and the `Host` header).
    pub host: &'a str,
    /// The checked address to connect to (pinned: no second resolution).
    pub addr: SocketAddr,
    /// The Standard Webhooks headers.
    pub headers: Vec<(&'static str, String)>,
    /// The JSON body.
    pub body: &'a [u8],
}

/// The network a delivery uses: name resolution and one HTTPS POST to a pinned address. [`HttpNet`] is the real
/// one; tests pass their own.
#[async_trait::async_trait]
pub trait Net: Send + Sync {
    /// Every address `host` resolves to.
    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String>;
    /// Sends the request; the answer's status, or why there was none.
    async fn post(&self, req: Outgoing<'_>) -> Result<u16, String>;
}

/// The real network: the system resolver (names looked up as absolute, so no search domain applies) and `reqwest`
/// (rustls) whose only resolver answers the checked address for any name it is asked — the connection can reach
/// nothing the guard did not check, whatever form the host takes — with no proxy, no redirects and
/// [`ATTEMPT_TIMEOUT_SECS`] for the lookup and for the request each.
#[derive(Debug, Clone, Copy, Default)]
pub struct HttpNet;

/// The resolver of one attempt: every name resolves to the address the guard checked.
#[derive(Debug, Clone, Copy)]
struct Pinned(SocketAddr);

impl reqwest::dns::Resolve for Pinned {
    fn resolve(&self, _name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let addrs: reqwest::dns::Addrs = Box::new(std::iter::once(self.0));
        Box::pin(std::future::ready(Ok(addrs)))
    }
}

impl HttpNet {
    /// The client of one attempt, pinned to `addr`.
    ///
    /// # Errors
    /// The client cannot be built.
    pub fn client(addr: SocketAddr) -> Result<reqwest::Client, String> {
        let timeout = std::time::Duration::from_secs(ATTEMPT_TIMEOUT_SECS);
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(timeout)
            .connect_timeout(timeout)
            .dns_resolver(std::sync::Arc::new(Pinned(addr)))
            .user_agent("Ever-Ops-Webhooks/1")
            .build()
            .map_err(|e| e.to_string())
    }
}

#[async_trait::async_trait]
impl Net for HttpNet {
    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        let absolute = format!("{}.", host.trim_end_matches('.'));
        let lookup = tokio::net::lookup_host((absolute.as_str(), port));
        match tokio::time::timeout(std::time::Duration::from_secs(ATTEMPT_TIMEOUT_SECS), lookup)
            .await
        {
            Ok(Ok(addrs)) => Ok(addrs.collect()),
            Ok(Err(_)) => Err("no answer".to_owned()),
            Err(_) => Err("the lookup timed out".to_owned()),
        }
    }

    async fn post(&self, req: Outgoing<'_>) -> Result<u16, String> {
        let client = Self::client(req.addr)?;
        let mut r = client.post(req.url.as_str()).body(req.body.to_vec());
        for (name, value) in &req.headers {
            r = r.header(*name, value);
        }
        let answer = r.send().await.map_err(|e| {
            let kind = if e.is_timeout() {
                "timed out after 5 s"
            } else if e.is_connect() {
                "connection failed"
            } else {
                "request failed"
            };
            let mut cause = String::new();
            let mut source = std::error::Error::source(&e);
            while let Some(s) = source {
                cause = s.to_string();
                source = s.source();
            }
            let msg = if cause.is_empty() {
                kind.to_owned()
            } else {
                format!("{kind}: {cause}")
            };
            msg.chars().take(300).collect::<String>()
        })?;
        Ok(answer.status().as_u16())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    /// The pinned client reaches the checked address whatever name the URL carries — a trailing dot, a name no DNS
    /// knows — and never follows a redirect.
    #[tokio::test]
    async fn the_client_connects_only_to_the_pinned_address() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|_| unreachable!());
        let addr = listener.local_addr().unwrap_or_else(|_| unreachable!());
        tokio::spawn(async move {
            for _ in 0..3 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\n\
                          Content-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            }
        });
        let client = HttpNet::client(addr).unwrap_or_else(|_| unreachable!());
        for host in [
            "nonexistent.invalid",
            "nonexistent.invalid.",
            "evil.example.com.",
        ] {
            let url = format!("http://{host}:{}/hook", addr.port());
            let answer = client.post(&url).send().await;
            assert_eq!(
                answer.map(|a| a.status().as_u16()).ok(),
                Some(302),
                "{host}: pinned, and the redirect is not followed"
            );
        }
    }
}
