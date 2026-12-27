// SPDX-License-Identifier: Apache-2.0
//! The server's own variables (deployment-spec §2.3); each crate reads the rest itself.

use std::net::IpAddr;

use ever_ops_core::env::{ConfigError, Env, Source};
use ever_ops_core::roles::{Mode, Role};

/// Where sign-in mail goes (`EVER_OPS_MAIL_PROVIDER`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MailProvider {
    /// Nothing is delivered (logged as a warning).
    None,
    /// `EVER_OPS_SMTP_URL`.
    Smtp { url: String, from: String },
    /// `EVER_OPS_RESEND_API_KEY`.
    Resend { api_key: String, from: String },
}

/// Resolved once at boot.
#[derive(Debug, Clone)]
pub(crate) struct ServerConfig {
    pub(crate) mode: Mode,
    pub(crate) bind: IpAddr,
    pub(crate) port_api: u16,
    pub(crate) port_instance: u16,
    pub(crate) port_hooks: u16,
    pub(crate) port_gateway: u16,
    pub(crate) port_metrics: u16,
    pub(crate) database_url: Option<String>,
    pub(crate) worker_database_url: Option<String>,
    pub(crate) pool_size: u32,
    pub(crate) mail: MailProvider,
}

impl ServerConfig {
    pub(crate) fn from_env<S: Source>(env: &Env<S>, roles: &[Role]) -> Result<Self, ConfigError> {
        let mode: Mode = env.parse_required("EVER_OPS_MODE")?;
        let needs_app_db = roles
            .iter()
            .any(|r| matches!(r, Role::Api | Role::Instance | Role::Hooks));
        let needs_sys_db = roles
            .iter()
            .any(|r| matches!(r, Role::Api | Role::Worker | Role::Instance | Role::Hooks));
        let database_url = if needs_app_db {
            Some(env.required("EVER_OPS_DATABASE_URL")?)
        } else {
            env.optional("EVER_OPS_DATABASE_URL")?
        };
        let worker_database_url = if needs_sys_db {
            Some(env.required("EVER_OPS_WORKER_DATABASE_URL")?)
        } else {
            env.optional("EVER_OPS_WORKER_DATABASE_URL")?
        };
        // the api role mails sign-in links (required); the worker mails the activation link of an Ever Now
        // purchase and reads the same variables when they are set (without them nothing leaves the worker)
        let provider = if roles.contains(&Role::Api) {
            Some(env.required("EVER_OPS_MAIL_PROVIDER")?)
        } else if roles.contains(&Role::Worker) {
            env.optional("EVER_OPS_MAIL_PROVIDER")?
        } else {
            None
        };
        let mail = match provider.as_deref() {
            None | Some("none") => MailProvider::None,
            Some("smtp") => MailProvider::Smtp {
                url: env.required("EVER_OPS_SMTP_URL")?,
                from: env.required("EVER_OPS_MAIL_FROM")?,
            },
            Some("resend") => MailProvider::Resend {
                api_key: env.required("EVER_OPS_RESEND_API_KEY")?,
                from: env.required("EVER_OPS_MAIL_FROM")?,
            },
            Some(other) => {
                return Err(ConfigError::Malformed {
                    name: "EVER_OPS_MAIL_PROVIDER".to_owned(),
                    reason: format!("`{other}` is not resend, smtp or none"),
                });
            }
        };
        Ok(Self {
            mode,
            bind: env.parse_or("EVER_OPS_BIND", IpAddr::from([0, 0, 0, 0]))?,
            port_api: env.parse_or("EVER_OPS_PORT_API", 8080)?,
            port_instance: env.parse_or("EVER_OPS_PORT_INSTANCE", 8443)?,
            port_hooks: env.parse_or("EVER_OPS_PORT_HOOKS", 8082)?,
            port_gateway: env.parse_or("EVER_OPS_PORT_GATEWAY", 8081)?,
            port_metrics: env.parse_or("EVER_OPS_PORT_METRICS", 9090)?,
            database_url,
            worker_database_url,
            pool_size: env.parse_or("EVER_OPS_DB_POOL_SIZE", 16)?,
            mail,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env<HashMap<String, String>> {
        Env::from_source(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn gateway_only_needs_no_database() {
        let cfg = ServerConfig::from_env(&env(&[("EVER_OPS_MODE", "hosted")]), &[Role::Gateway]);
        assert!(cfg.is_ok_and(|c| c.database_url.is_none() && c.port_gateway == 8081));
    }

    #[test]
    fn api_needs_databases_and_a_mail_provider() {
        let base = [
            ("EVER_OPS_MODE", "selfhost"),
            ("EVER_OPS_DATABASE_URL", "postgres://a"),
            ("EVER_OPS_WORKER_DATABASE_URL", "postgres://w"),
        ];
        assert!(ServerConfig::from_env(&env(&base), &[Role::Api]).is_err());
        let mut with_mail = base.to_vec();
        with_mail.push(("EVER_OPS_MAIL_PROVIDER", "smtp"));
        with_mail.push(("EVER_OPS_SMTP_URL", "smtp://mailpit:1025"));
        with_mail.push(("EVER_OPS_MAIL_FROM", "Ever Ops <notify@localhost>"));
        let cfg = ServerConfig::from_env(&env(&with_mail), &[Role::Api]);
        assert!(cfg.is_ok_and(|c| matches!(c.mail, MailProvider::Smtp { .. })));
        // the worker mails activation links with the same variables when they are set, and starts without them
        let cfg = ServerConfig::from_env(&env(&with_mail), &[Role::Worker]);
        assert!(cfg.is_ok_and(|c| matches!(c.mail, MailProvider::Smtp { .. })));
        let cfg = ServerConfig::from_env(&env(&base), &[Role::Worker]);
        assert!(cfg.is_ok_and(|c| matches!(c.mail, MailProvider::None)));
        let bad = [
            ("EVER_OPS_MODE", "selfhost"),
            ("EVER_OPS_MAIL_PROVIDER", "carrier-pigeon"),
        ];
        assert!(ServerConfig::from_env(&env(&bad), &[Role::Gateway]).is_ok());
    }
}
