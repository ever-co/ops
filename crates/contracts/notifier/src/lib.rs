// SPDX-License-Identifier: Apache-2.0
//! The notifier contract (tier T1): how Ever Ops sends transactional mail (sign-in links first).
//!
//! Delivery plugins (`notify` for SMTP / none, `mail-resend` for Resend) implement [`MailSender`];
//! the composition root picks one from `EVER_OPS_MAIL_PROVIDER` (deployment-spec §2.3).

use async_trait::async_trait;

/// One message to one recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    /// Recipient address.
    pub to: String,
    /// Subject line.
    pub subject: String,
    /// Plain-text body (always present).
    pub text: String,
    /// Optional HTML body.
    pub html: Option<String>,
}

/// Why a message was not delivered.
#[derive(Debug, thiserror::Error)]
pub enum NotifyError {
    /// The provider refused or failed.
    #[error("mail delivery failed: {0}")]
    Delivery(String),
    /// The message itself is invalid (address, headers).
    #[error("invalid message: {0}")]
    Invalid(String),
}

/// A mail delivery channel.
#[async_trait]
pub trait MailSender: Send + Sync {
    /// The provider name (`smtp`, `resend`, `none`).
    fn provider(&self) -> &'static str;

    /// Whether messages actually leave the process (false for `none`).
    fn delivers(&self) -> bool {
        true
    }

    /// Sends one message.
    async fn send(&self, mail: &Mail) -> Result<(), NotifyError>;
}
