// SPDX-License-Identifier: Apache-2.0
//! `mail-resend`: mail delivery through Resend's HTTP API (tier T5), the hosted default
//! (`EVER_OPS_MAIL_PROVIDER=resend`, key `EVER_OPS_RESEND_API_KEY`).

use async_trait::async_trait;
use ever_ops_notifier_api::{Mail, MailSender, NotifyError};
use ever_ops_plugin_api::Plugin;

const ENDPOINT: &str = "https://api.resend.com/emails";

/// Resend delivery.
#[derive(Clone)]
pub struct ResendSender {
    client: reqwest::Client,
    api_key: String,
    from: String,
}

impl std::fmt::Debug for ResendSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResendSender")
            .field("from", &self.from)
            .finish_non_exhaustive()
    }
}

impl ResendSender {
    /// A sender with an API key and a `From` address.
    #[must_use]
    pub fn new(api_key: String, from: String) -> Self {
        Self {
            client: reqwest::Client::new(),
            api_key,
            from,
        }
    }
}

impl Plugin for ResendSender {
    fn id(&self) -> &'static str {
        "mail-resend"
    }
}

#[async_trait]
impl MailSender for ResendSender {
    fn provider(&self) -> &'static str {
        "resend"
    }

    async fn send(&self, mail: &Mail) -> Result<(), NotifyError> {
        let body = serde_json::json!({
            "from": self.from,
            "to": [mail.to],
            "subject": mail.subject,
            "text": mail.text,
            "html": mail.html,
        });
        let response = self
            .client
            .post(ENDPOINT)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| NotifyError::Delivery(e.to_string()))?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(NotifyError::Delivery(format!(
                "resend answered {}",
                response.status()
            )))
        }
    }
}
