// SPDX-License-Identifier: Apache-2.0
//! `notify`: transactional mail templates and the SMTP / none delivery channels (tier T5).
//!
//! `EVER_OPS_MAIL_PROVIDER=smtp` sends through `EVER_OPS_SMTP_URL` (`smtp://host:port` for a local
//! relay such as Mailpit, `smtps://user:pass@host:465` for TLS); `none` delivers nothing and says
//! so in the log (never the link itself — it is a credential). Resend lives in `mail-resend`.

use async_trait::async_trait;
use ever_ops_notifier_api::{Mail, MailSender, NotifyError};
use ever_ops_plugin_api::Plugin;
use lettre::message::{Mailbox, MultiPart, SinglePart, header::ContentType};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

/// The sign-in mail (magic link). `brand` is "Ever Ops" hosted, `EVER_OPS_BRAND_NAME` self-hosted.
#[must_use]
pub fn magic_link_mail(to: &str, link: &str, brand: &str, ttl_minutes: i32) -> Mail {
    let subject = format!("Your sign-in link for {brand}");
    let text = format!(
        "Sign in to {brand}:\n\n{link}\n\nThe link works once and expires in {ttl_minutes} minutes.\n\
         If you did not ask for it, ignore this e-mail.\n"
    );
    let html = format!(
        "<!doctype html><html><body style=\"font-family:system-ui,sans-serif;background:#0f0f10;color:#ededed;padding:24px\">\
         <p>Sign in to <strong>{brand}</strong>:</p>\
         <p><a href=\"{link}\" style=\"color:#ff5a4f\">Sign in</a></p>\
         <p style=\"color:#9a9a9a\">The link works once and expires in {ttl_minutes} minutes. \
         If you did not ask for it, ignore this e-mail.</p></body></html>"
    );
    Mail {
        to: to.to_owned(),
        subject,
        text,
        html: Some(html),
    }
}

/// SMTP delivery.
pub struct SmtpSender {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl std::fmt::Debug for SmtpSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpSender")
            .field("from", &self.from.to_string())
            .finish_non_exhaustive()
    }
}

impl SmtpSender {
    /// Builds a sender from `EVER_OPS_SMTP_URL` and `EVER_OPS_MAIL_FROM`.
    pub fn new(smtp_url: &str, from: &str) -> Result<Self, NotifyError> {
        let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(smtp_url)
            .map_err(|e| NotifyError::Invalid(format!("EVER_OPS_SMTP_URL: {e}")))?
            .build();
        let from: Mailbox = from
            .parse()
            .map_err(|e| NotifyError::Invalid(format!("EVER_OPS_MAIL_FROM: {e}")))?;
        Ok(Self { transport, from })
    }
}

impl Plugin for SmtpSender {
    fn id(&self) -> &'static str {
        "notify"
    }
}

#[async_trait]
impl MailSender for SmtpSender {
    fn provider(&self) -> &'static str {
        "smtp"
    }

    async fn send(&self, mail: &Mail) -> Result<(), NotifyError> {
        let to: Mailbox = mail
            .to
            .parse()
            .map_err(|e| NotifyError::Invalid(format!("to: {e}")))?;
        let builder = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(mail.subject.clone());
        let message = match &mail.html {
            Some(html) => builder.multipart(
                MultiPart::alternative()
                    .singlepart(
                        SinglePart::builder()
                            .header(ContentType::TEXT_PLAIN)
                            .body(mail.text.clone()),
                    )
                    .singlepart(
                        SinglePart::builder()
                            .header(ContentType::TEXT_HTML)
                            .body(html.clone()),
                    ),
            ),
            None => builder
                .header(ContentType::TEXT_PLAIN)
                .body(mail.text.clone()),
        }
        .map_err(|e| NotifyError::Invalid(e.to_string()))?;
        self.transport
            .send(message)
            .await
            .map_err(|e| NotifyError::Delivery(e.to_string()))?;
        Ok(())
    }
}

/// `EVER_OPS_MAIL_PROVIDER=none`: nothing leaves the process.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoMail;

impl Plugin for NoMail {
    fn id(&self) -> &'static str {
        "notify"
    }
}

#[async_trait]
impl MailSender for NoMail {
    fn provider(&self) -> &'static str {
        "none"
    }

    fn delivers(&self) -> bool {
        false
    }

    async fn send(&self, mail: &Mail) -> Result<(), NotifyError> {
        tracing::warn!(
            subject = %mail.subject,
            "EVER_OPS_MAIL_PROVIDER=none: message not delivered (configure smtp or resend)"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_link_mail_carries_the_link_and_expiry() {
        let mail = magic_link_mail(
            "a@example.com",
            "https://m.example.test/auth/magic?token=t",
            "Ever Ops",
            15,
        );
        assert!(
            mail.text
                .contains("https://m.example.test/auth/magic?token=t")
        );
        assert!(mail.text.contains("15 minutes"));
        assert!(
            mail.html
                .as_deref()
                .is_some_and(|h| h.contains("href=\"https://m.example.test"))
        );
        assert!(
            SmtpSender::new("smtp://127.0.0.1:1025", "Ever Ops <notify@m.example.test>").is_ok()
        );
        assert!(SmtpSender::new("smtp://127.0.0.1:1025", "not an address").is_err());
    }
}
