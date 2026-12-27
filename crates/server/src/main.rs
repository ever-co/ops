// SPDX-License-Identifier: Apache-2.0
//! `ever-ops-server` — the one Ever Ops server binary (architecture §12 P1).
//!
//! `ever-ops-server --roles api,worker,gateway,instance,hooks` (default: every role, as the self-host
//! all-in-one image runs it); the hosted service runs one role set per Deployment (deployment-spec §2).
//! Configuration is environment variables only, prefix `EVER_OPS_`.

mod config;

use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use clap::Parser;
use ever_ops_core::roles::Role;
use tokio::sync::watch;

use crate::config::{MailProvider, ServerConfig};

#[derive(Debug, Parser)]
#[command(name = "ever-ops-server", version = ever_ops_core::BUILD_SHA, about = "Ever Ops server (operations engine for operated agents)")]
struct Args {
    /// Roles to run in this process (comma-separated): api, worker, gateway, instance, hooks.
    #[arg(
        long,
        env = "EVER_OPS_ROLES",
        default_value = "api,worker,gateway,instance,hooks"
    )]
    roles: String,
}

fn main() -> ExitCode {
    let roles = Args::parse().roles;
    let filter =
        ever_ops_core::env::process_var("EVER_OPS_LOG").unwrap_or_else(|| "info".to_owned());
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_new(filter).unwrap_or_else(|_| "info".into()),
        )
        .with_target(false)
        .init();
    for name in ever_ops_core::env::unprefixed_lookalikes() {
        tracing::warn!(variable = %name, "unprefixed variable is set but never read (Ever Ops reads EVER_OPS_* only)");
    }
    for (former, current, both) in ever_ops_core::env::former_names_in_use() {
        if both {
            tracing::warn!(
                variable = former,
                use_instead = current,
                "renamed variable: both names are set; the former one is IGNORED"
            );
        } else {
            tracing::warn!(
                variable = former,
                use_instead = current,
                "renamed variable: the former name is read as a fallback; set the current one"
            );
        }
    }
    let _sentry = glitchtip_dsn(&roles)
        .map(|dsn| sentry::init((dsn, glitchtip_options(&roles, &glitchtip_environment()))));
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            tracing::error!(error = %err, "cannot start the async runtime");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(&roles)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(error = format!("{err:#}"), "ever-ops stopped");
            ExitCode::FAILURE
        }
    }
}

async fn shutdown_signal(tx: watch::Sender<bool>) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown requested");
    let _ = tx.send(true);
}

async fn wait_for(mut rx: watch::Receiver<bool>) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            break;
        }
    }
}

async fn serve(
    name: &'static str,
    addr: SocketAddr,
    router: Router,
    rx: watch::Receiver<bool>,
) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("{name}: bind {addr}"))?;
    tracing::info!(role = name, %addr, "listening");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(wait_for(rx))
    .await
    .with_context(|| format!("{name} server"))
}

#[derive(Clone)]
struct MetricsState {
    api: Option<Arc<ever_ops_api::metrics::Metrics>>,
    worker: Option<Arc<ever_ops_worker::WorkerHealth>>,
    gateway: Option<Arc<ever_ops_gateway::metrics::GatewayMetrics>>,
    probe: Option<sqlx::PgPool>,
    ever_one: Option<Arc<EverOneProbe>>,
}

async fn metrics_text(State(state): State<MetricsState>) -> String {
    let mut out = state.api.map(|m| m.render()).unwrap_or_default();
    if let Some(w) = state.worker {
        out.push_str(&w.metrics.render());
    }
    if let Some(g) = state.gateway {
        out.push_str(&g.render());
    }
    out
}

/// Ever One's reachability, refreshed in the background every 30 s with a 2 s timeout (the readiness probe
/// itself never waits on Ever One, and a probe every 10 s never loads it). `gates` = the process is the
/// worker alone: only then does an unreachable Ever One make it not ready (jobs simply stay due, §8A; an
/// api pod or the all-in-one process keeps serving and only reports it).
struct EverOneProbe {
    last: std::sync::RwLock<Option<Result<(), String>>>,
    gates: bool,
}

impl EverOneProbe {
    fn spawn(provisioner: Arc<dyn ever_ops_platform_api::Provisioner>, gates: bool) -> Arc<Self> {
        let probe = Arc::new(Self {
            last: std::sync::RwLock::new(None),
            gates,
        });
        let me = probe.clone();
        tokio::spawn(async move {
            loop {
                let result =
                    match tokio::time::timeout(Duration::from_secs(2), provisioner.reachable())
                        .await
                    {
                        Ok(Ok(())) => Ok(()),
                        Ok(Err(e)) => Err(e.to_string()),
                        Err(_) => Err("no answer within 2 s".to_owned()),
                    };
                if let Err(reason) = &result {
                    tracing::warn!(%reason, "Ever One unreachable");
                }
                if let Ok(mut last) = me.last.write() {
                    *last = Some(result);
                }
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });
        probe
    }

    /// `ok`, `unreachable` or `pending` (not asked yet).
    fn state(&self) -> &'static str {
        match self.last.read().ok().and_then(|l| l.clone()) {
            Some(Ok(())) => "ok",
            Some(Err(_)) => "unreachable",
            None => "pending",
        }
    }
}

/// Readiness with dependency checks (observability-spec §1): the database for every role, and Ever One
/// when a provisioner is configured (it fails readiness only for a worker-only process). Valkey and
/// OpenBao are reported `not_used`: Valkey never decides readiness (without it, or while it is down,
/// the gateway's router polls Postgres and `ever_ops_gw_degraded_mode` reads 1; rate limits are
/// in-process), and secrets reach the pods through ESO, so the binary holds no OpenBao token to
/// validate.
async fn readyz(State(state): State<MetricsState>) -> (StatusCode, axum::Json<serde_json::Value>) {
    let db = match &state.probe {
        Some(pool) => match ever_ops_db::ping(pool).await {
            Ok(()) => "ok".to_owned(),
            Err(_) => "unreachable".to_owned(),
        },
        None => "not_used".to_owned(),
    };
    let (ever_one, gates) = state
        .ever_one
        .as_ref()
        .map_or(("not_used", false), |p| (p.state(), p.gates));
    let ready = db != "unreachable" && !(gates && ever_one == "unreachable");
    (
        if ready {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        axum::Json(serde_json::json!({
            "status": if ready { "ready" } else { "not_ready" },
            "checks": { "db": db, "ever_one": ever_one, "valkey": "not_used", "openbao": "not_used" },
        })),
    )
}

/// Ever Now in the worker — "List on Ever Now" and purchases in: Ever Now's URL + the connectors key + this
/// instance's public URL, the mail channel of activation links and the push switch. `None` without the URL
/// or the key.
fn ever_now_jobs<S: ever_ops_core::env::Source>(
    env: &ever_ops_core::env::Env<S>,
    mode: ever_ops_core::roles::Mode,
    mail: Arc<dyn ever_ops_notifier_api::MailSender>,
) -> Result<Option<ever_ops_worker::jobs::EverNowJobs>> {
    Ok(
        if let (Some(base_url), Some(kek)) = (
            env.url("EVER_OPS_EVER_NOW_URL")?,
            env.optional("EVER_OPS_CONNECTORS_KEK")?,
        ) {
            let kek = ever_ops_auth::sealed::SealKey::parse(&kek)
                .map_err(|e| anyhow::anyhow!("EVER_OPS_CONNECTORS_KEK: {e}"))?;
            let instance_url = env.required("EVER_OPS_PUBLIC_URL")?;
            // "List on Ever Now" writes to Ever Now (accounts, profiles, pause). A hosted instance does that only when
            // told to: its workspaces' accounts may be managed on Ever Now's side, and a push would pause what the
            // catalogue here cannot vouch for. A self-hosted instance pushes unless told not to.
            let push = match env.optional("EVER_OPS_EVER_NOW_PUSH")?.as_deref() {
                Some("on") => true,
                Some("off") => false,
                None => mode == ever_ops_core::roles::Mode::Selfhost,
                Some(other) => {
                    anyhow::bail!("EVER_OPS_EVER_NOW_PUSH is `on` or `off`, not `{other}`")
                }
            };
            if !push {
                tracing::info!(
                    "EVER_OPS_EVER_NOW_PUSH is off: the worker reads Ever Now (events, sales) and writes nothing to it"
                );
            }
            if !mail.delivers() {
                tracing::warn!(
                    "EVER_OPS_MAIL_PROVIDER is not set for the worker: the activation link of an Ever Now purchase is                  not mailed (issue it with `ever-ops-admin ever-now activation-link`)"
                );
            }
            Some(ever_ops_worker::jobs::EverNowJobs {
                mail,
                brand: env
                    .optional("EVER_OPS_BRAND_NAME")?
                    .unwrap_or_else(|| "Ever Ops".to_owned()),
                // purchases in: how often each linked workspace's events are replayed (a missed delivery arrives then)
                catch_up_every: std::time::Duration::from_secs(
                    env.parse_or("EVER_OPS_EVER_NOW_CATCH_UP_SECS", 300_u64)?
                        .clamp(10, 86_400),
                ),
                push,
                // every price Ever Ops shows is read from Ever Now: how often the linked listings are read back
                read_back_every: std::time::Duration::from_secs(
                    env.parse_or("EVER_OPS_EVER_NOW_READ_BACK_SECS", 3_600_u64)?
                        .clamp(60, 86_400),
                ),
                ..ever_ops_worker::jobs::EverNowJobs::new(
                    base_url,
                    ever_ops_domain_catalog::evernow::EverNowSettings { kek, instance_url },
                )
            })
        } else {
            tracing::info!(
                "no EVER_OPS_EVER_NOW_URL / EVER_OPS_CONNECTORS_KEK: Ever Now listing and purchase jobs are not run"
            );
            None
        },
    )
}

/// The worker's job handlers: Ever One's Provisioner from `EVER_OPS_EVER_ONE_*` (api-spec §8A), or
/// the in-memory `platform-fake` with `EVER_OPS_EVER_ONE=fake` (self-host test stacks only; the former
/// `EVER_OPS_PLATFORM*` names are read as fallbacks). Without either, instance jobs stay due.
fn worker_jobs<S: ever_ops_core::env::Source>(
    env: &ever_ops_core::env::Env<S>,
    mode: ever_ops_core::roles::Mode,
    mail: Arc<dyn ever_ops_notifier_api::MailSender>,
) -> Result<ever_ops_worker::Jobs> {
    use ever_ops_platform_api::Provisioner;
    let provisioner: Option<Arc<dyn Provisioner>> = match env
        .renamed("EVER_OPS_EVER_ONE", &["EVER_OPS_PLATFORM"])?
        .map(|(v, _)| v)
        .as_deref()
    {
        Some("fake") if mode == ever_ops_core::roles::Mode::Selfhost => Some(Arc::new(
            ever_ops_plugin_platform_fake::FakeProvisioner::new(),
        )),
        Some("fake") => anyhow::bail!("EVER_OPS_EVER_ONE=fake is for self-hosted test stacks only"),
        Some("ever-one") | None => {
            match ever_ops_plugin_platform_ever_one::PlatformConfig::from_env(env, mode)? {
                Some(c) => Some(Arc::new(
                    ever_ops_plugin_platform_ever_one::PlatformEverOne::new(&c)
                        .map_err(|e| anyhow::anyhow!("EVER_OPS_EVER_ONE_*: {e}"))?,
                )),
                None => None,
            }
        }
        Some(other) => anyhow::bail!("EVER_OPS_EVER_ONE is `ever-one` or `fake`, not `{other}`"),
    };
    let provision = ever_ops_domain_instances::provision::ProvisionConfig {
        residency: env
            .renamed(
                "EVER_OPS_EVER_ONE_RESIDENCY",
                &["EVER_OPS_PLATFORM_RESIDENCY"],
            )?
            .map_or_else(|| "eu".to_owned(), |(v, _)| v),
        ..Default::default()
    };
    if provisioner.is_none() {
        tracing::info!("no Ever One provisioner configured: instance.provision jobs stay due");
    }
    let evernow = ever_now_jobs(env, mode, mail.clone())?;
    let brand = env
        .optional("EVER_OPS_BRAND_NAME")?
        .unwrap_or_else(|| "Ever Ops".to_owned());
    // outbound webhooks: the connectors key opens the signing secrets; the allow-list is self-host only
    let allow_hosts = ever_ops_plugin_webhooks::allow_hosts(
        env.optional("EVER_OPS_WEBHOOKS_ALLOW_HOSTS")?.as_deref(),
    );
    if mode == ever_ops_core::roles::Mode::Hosted && !allow_hosts.is_empty() {
        anyhow::bail!(
            "EVER_OPS_WEBHOOKS_ALLOW_HOSTS: a hosted instance makes no exception to the webhook SSRF guard"
        );
    }
    let webhooks = if let Some(kek) = env.optional("EVER_OPS_CONNECTORS_KEK")? {
        Some(ever_ops_worker::jobs::WebhookJobs {
            settings: ever_ops_plugin_webhooks::deliver::DeliverySettings {
                kek: ever_ops_auth::sealed::SealKey::parse(&kek)
                    .map_err(|e| anyhow::anyhow!("EVER_OPS_CONNECTORS_KEK: {e}"))?,
                allow_hosts,
            },
            net: Arc::new(ever_ops_plugin_webhooks::HttpNet),
        })
    } else {
        tracing::info!("no EVER_OPS_CONNECTORS_KEK: outbound webhooks are not delivered");
        None
    };
    let events_pull_every = std::time::Duration::from_secs(
        env.parse_or("EVER_OPS_EVER_ONE_EVENTS_PULL_SECS", 30_u64)?
            .clamp(1, 3600),
    );
    Ok(ever_ops_worker::Jobs {
        provisioner,
        provision,
        evernow,
        webhooks,
        events_pull_every,
        mail,
        brand,
    })
}

/// The mail channel `EVER_OPS_MAIL_PROVIDER` names: the api role's sign-in links and the worker's activation
/// links go out through it.
fn mail_sender(provider: &MailProvider) -> Result<Arc<dyn ever_ops_notifier_api::MailSender>> {
    Ok(match provider {
        MailProvider::None => Arc::new(ever_ops_plugin_notify::NoMail),
        MailProvider::Smtp { url, from } => {
            Arc::new(ever_ops_plugin_notify::SmtpSender::new(url, from)?)
        }
        MailProvider::Resend { api_key, from } => Arc::new(
            ever_ops_plugin_mail_resend::ResendSender::new(api_key.clone(), from.clone()),
        ),
    })
}

#[allow(clippy::too_many_lines)]
async fn run(roles_arg: &str) -> Result<()> {
    let roles = ever_ops_core::roles::parse_roles(roles_arg).map_err(anyhow::Error::msg)?;
    let env = ever_ops_core::env::Env::process();
    let cfg = ServerConfig::from_env(&env, &roles)?;
    tracing::info!(
        version = ever_ops_core::VERSION,
        build = ever_ops_core::BUILD_SHA,
        mode = %cfg.mode,
        roles = %roles.iter().map(|r| r.as_str()).collect::<Vec<_>>().join(","),
        "ever-ops starting"
    );
    let host = ever_ops_plugin_host::Host::from_env(&env, cfg.mode)?;

    let app_pool = match &cfg.database_url {
        Some(url) => Some(
            ever_ops_db::connect(url, cfg.pool_size, "ever-ops:app")
                .await
                .context("EVER_OPS_DATABASE_URL")?,
        ),
        None => None,
    };
    let sys_pool = match &cfg.worker_database_url {
        Some(url) => Some(
            ever_ops_db::connect(url, cfg.pool_size.min(8), "ever-ops:system")
                .await
                .context("EVER_OPS_WORKER_DATABASE_URL")?,
        ),
        None => None,
    };
    if let Some(sys) = &sys_pool {
        let status = ever_ops_db::ensure_up_to_date(sys)
            .await
            .context("schema check")?;
        tracing::info!(
            applied = status.applied.len(),
            "database schema is at this binary's head"
        );
    }

    let (tx, rx) = watch::channel(false);
    tokio::spawn(shutdown_signal(tx));
    let mut tasks = tokio::task::JoinSet::new();
    let mut api_metrics = None;
    let mut worker_health = None;
    let mut gateway_metrics = None;
    let mut ever_one = None;
    // the enabled connector plugins: the api role connects tools with them, the gateway role verifies their webhooks
    let connectors = ever_ops_gateway::connectors_from_env(&env, cfg.mode)?;

    let http_roles = [Role::Api, Role::Instance, Role::Hooks];
    if roles.iter().any(|r| http_roles.contains(r)) {
        let (Some(app), Some(sys)) = (app_pool.clone(), sys_pool.clone()) else {
            anyhow::bail!(
                "roles api/instance/hooks need EVER_OPS_DATABASE_URL and EVER_OPS_WORKER_DATABASE_URL"
            );
        };
        let mail = mail_sender(&cfg.mail)?;
        let api_cfg = ever_ops_api::ApiConfig::from_env(&env)?;
        let sign_in = ever_ops_auth::issuers::from_env(&env)?;
        let ids = |list: &[ever_ops_auth::issuers::OidcIssuer]| {
            list.iter()
                .map(|i| i.id.as_str())
                .collect::<Vec<_>>()
                .join(",")
        };
        tracing::info!(
            web = %ids(&sign_in.oidc),
            admin = %ids(&sign_in.admin_oidc),
            "sign-in: magic link + OIDC issuers (EVER_OPS_OIDC_ISSUERS / EVER_OPS_OIDC_ADMIN_ISSUERS)"
        );
        let state = ever_ops_api::ApiState::new(
            app,
            sys,
            mail,
            host.clone(),
            api_cfg,
            sign_in,
            roles.clone(),
        )
        .with_connectors(connectors.clone());
        api_metrics = Some(state.metrics());
        if roles.contains(&Role::Api) {
            tasks.spawn(serve(
                "api",
                SocketAddr::new(cfg.bind, cfg.port_api),
                ever_ops_api::api_router(state.clone()),
                rx.clone(),
            ));
        }
        if roles.contains(&Role::Instance) {
            let addr = SocketAddr::new(cfg.bind, cfg.port_instance);
            let router = ever_ops_api::instance_router(state.clone());
            if let Some(tls) = ever_ops_api::instance::InstanceTls::from_env(&env)? {
                let listener = tokio::net::TcpListener::bind(addr)
                    .await
                    .with_context(|| format!("instance: bind {addr}"))?;
                tracing::info!(role = "instance", %addr, "listening (mTLS, Instance CA)");
                let rx_instance = rx.clone();
                tasks.spawn(async move {
                    ever_ops_api::instance::serve_mtls(
                        listener,
                        router,
                        tls,
                        wait_for(rx_instance),
                    )
                    .await;
                    Ok(())
                });
            } else {
                tracing::warn!(
                    "EVER_OPS_INSTANCE_TLS_* not set: the instance role runs without mTLS and refuses every instance call"
                );
                tasks.spawn(serve("instance", addr, router, rx.clone()));
            }
        }
        if roles.contains(&Role::Hooks) {
            tasks.spawn(serve(
                "hooks",
                SocketAddr::new(cfg.bind, cfg.port_hooks),
                ever_ops_api::hooks_router(state),
                rx.clone(),
            ));
        }
    }
    if roles.contains(&Role::Gateway) {
        let Some(sys) = sys_pool.clone() else {
            anyhow::bail!("role gateway needs EVER_OPS_WORKER_DATABASE_URL");
        };
        let kek = if let Some(raw) = env.optional("EVER_OPS_CONNECTORS_KEK")? {
            Some(
                ever_ops_auth::sealed::SealKey::parse(&raw)
                    .map_err(|e| anyhow::anyhow!("EVER_OPS_CONNECTORS_KEK: {e}"))?,
            )
        } else {
            tracing::warn!(
                "EVER_OPS_CONNECTORS_KEK not set: the gateway verifies no tool webhook (503 not_configured)"
            );
            None
        };
        let bus =
            ever_ops_gateway::bus::BusConfig::from_env(&env)?.map(ever_ops_gateway::bus::Bus::new);
        if bus.is_none() {
            tracing::info!(
                "no Valkey configured: the gateway's router polls Postgres (ever_ops_gw_degraded_mode = 1)"
            );
        }
        let state = ever_ops_gateway::GatewayState::new(sys, kek, connectors.clone(), bus);
        gateway_metrics = Some(state.metrics());
        tasks.spawn(serve(
            "gateway",
            SocketAddr::new(cfg.bind, cfg.port_gateway),
            ever_ops_gateway::router(state),
            rx.clone(),
        ));
    }
    if roles.contains(&Role::Worker) {
        let Some(sys) = sys_pool.clone() else {
            anyhow::bail!("role worker needs EVER_OPS_WORKER_DATABASE_URL");
        };
        let health = Arc::new(ever_ops_worker::WorkerHealth::default());
        worker_health = Some(health.clone());
        let jobs = Arc::new(worker_jobs(&env, cfg.mode, mail_sender(&cfg.mail)?)?);
        ever_one.clone_from(&jobs.provisioner);
        // how often the worker looks for due jobs (default 5 s: a catalogue edit reaches Ever Now within
        // seconds — the acceptance bound is 60 s)
        let worker_tick =
            Duration::from_millis(env.parse_or("EVER_OPS_WORKER_TICK_MS", 5_000_u64)?.max(200));
        let rx_worker = rx.clone();
        tasks.spawn(async move {
            ever_ops_worker::run(sys, health, worker_tick, jobs, wait_for(rx_worker)).await;
            Ok(())
        });
    }
    let metrics = Router::new()
        .route("/metrics", get(metrics_text))
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(readyz))
        .with_state(MetricsState {
            api: api_metrics,
            worker: worker_health,
            gateway: gateway_metrics,
            probe: sys_pool.or(app_pool),
            ever_one: ever_one.map(|p| EverOneProbe::spawn(p, roles == [Role::Worker])),
        });
    tasks.spawn(serve(
        "metrics",
        SocketAddr::new(cfg.bind, cfg.port_metrics),
        metrics,
        rx.clone(),
    ));

    while let Some(done) = tasks.join_next().await {
        match done {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(err),
            Err(join) => anyhow::bail!("a role task panicked: {join}"),
        }
    }
    Ok(())
}

/// The GlitchTip DSN of this process (observability-spec §8: one project per app). A process that runs
/// one role uses `EVER_OPS_GLITCHTIP_DSN_<ROLE>` when set (`_API`, `_WORKER`, `_GATEWAY`, `_HOOKS`,
/// `_INSTANCE`), else the shared server DSN `EVER_OPS_GLITCHTIP_DSN` (the shared server DSN); the
/// all-in-one process uses the shared one. Events carry the `role` tag either way. No DSN: no reporting
/// (optional for self-hosters).
fn glitchtip_dsn(roles: &str) -> Option<String> {
    let set = ever_ops_core::env::process_var;
    primary_role(roles)
        .and_then(|role| {
            set(&format!(
                "EVER_OPS_GLITCHTIP_DSN_{}",
                role.to_ascii_uppercase()
            ))
        })
        .or_else(|| set("EVER_OPS_GLITCHTIP_DSN"))
}

/// The GlitchTip project a process reports to: `worker` or `gateway` alone, `api` for the api pod
/// (`api,instance,hooks`), `instance` / `hooks` alone; none for the all-in-one process (shared DSN).
fn primary_role(roles: &str) -> Option<&'static str> {
    let set: Vec<&str> = roles
        .split(',')
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .collect();
    let only = |r: &str| set.len() == 1 && set[0] == r;
    if only("worker") {
        Some("worker")
    } else if only("gateway") {
        Some("gateway")
    } else if set.contains(&"api") && set.iter().all(|r| ["api", "instance", "hooks"].contains(r)) {
        Some("api")
    } else if only("instance") {
        Some("instance")
    } else if only("hooks") {
        Some("hooks")
    } else {
        None
    }
}

/// The GlitchTip `environment`: `EVER_OPS_ENV` when set, else from `EVER_OPS_PUBLIC_URL`'s host
/// (`ops-dev.*` → `dev`, `ops-stage.*` → `stage`, `ops.*` → `prod`), else `selfhost`.
fn glitchtip_environment() -> String {
    let set = ever_ops_core::env::process_var;
    set("EVER_OPS_ENV").unwrap_or_else(|| environment_of(set("EVER_OPS_PUBLIC_URL").as_deref()))
}

fn environment_of(public_url: Option<&str>) -> String {
    let host = public_url
        .and_then(|u| url::Url::parse(u).ok())
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    match host.as_str() {
        "ops-app-dev.ever.co" => "dev".to_owned(),
        "ops-app-stage.ever.co" => "stage".to_owned(),
        "ops-app.ever.co" => "prod".to_owned(),
        _ => "selfhost".to_owned(),
    }
}

/// Sentry-protocol client options for GlitchTip: release = build sha, the environment, the
/// `role` tag, no default PII.
fn glitchtip_options(roles: &str, environment: &str) -> sentry::ClientOptions {
    let mut options = sentry::ClientOptions::default();
    options.release = Some(ever_ops_core::BUILD_SHA.into());
    options.environment = Some(environment.to_owned().into());
    options.send_default_pii = false;
    let role = roles.replace(' ', "");
    options.before_send = Some(Arc::new(move |mut event| {
        event.tags.insert("role".to_owned(), role.clone());
        Some(event)
    }));
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glitchtip_environment_follows_the_public_host() {
        assert_eq!(environment_of(Some("https://ops-app-dev.ever.co")), "dev");
        assert_eq!(
            environment_of(Some("https://ops-app-stage.ever.co")),
            "stage"
        );
        assert_eq!(environment_of(Some("https://ops-app.ever.co")), "prod");
        assert_eq!(environment_of(Some("http://localhost:3000")), "selfhost");
        assert_eq!(environment_of(Some("https://m.acme.example")), "selfhost");
        assert_eq!(primary_role("api,instance,hooks"), Some("api"));
        assert_eq!(primary_role("worker"), Some("worker"));
        assert_eq!(primary_role("api,worker,gateway,instance,hooks"), None);
        assert_eq!(environment_of(None), "selfhost");
    }

    async fn state(
        ever_one: Option<Arc<dyn ever_ops_platform_api::Provisioner>>,
        worker_only: bool,
    ) -> MetricsState {
        let probe = ever_one.map(|p| EverOneProbe::spawn(p, worker_only));
        if let Some(p) = &probe {
            for _ in 0..100 {
                if p.state() != "pending" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        MetricsState {
            api: None,
            worker: None,
            gateway: None,
            probe: None,
            ever_one: probe,
        }
    }

    #[tokio::test]
    async fn readyz_reports_each_dependency_and_fails_on_an_unreachable_one() {
        let (code, body) = readyz(State(state(None, true).await)).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body.0["checks"]["ever_one"], "not_used");
        assert_eq!(body.0["checks"]["openbao"], "not_used");
        let fake: Arc<dyn ever_ops_platform_api::Provisioner> =
            Arc::new(ever_ops_plugin_platform_fake::FakeProvisioner::new());
        let (code, body) = readyz(State(state(Some(fake), true).await)).await;
        assert_eq!(
            (code, body.0["checks"]["ever_one"].as_str()),
            (StatusCode::OK, Some("ok"))
        );
        // the control: an Ever One nobody answers on makes the worker not ready
        let config = ever_ops_plugin_platform_ever_one::PlatformConfig::fake(
            "http://127.0.0.1:9",
            "ever-ops",
        );
        let unreachable: Arc<dyn ever_ops_platform_api::Provisioner> = Arc::new(
            ever_ops_plugin_platform_ever_one::PlatformEverOne::new(&config)
                .unwrap_or_else(|e| panic!("client: {e}")),
        );
        let (code, body) = readyz(State(state(Some(unreachable.clone()), true).await)).await;
        assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body.0["status"], "not_ready");
        assert_eq!(body.0["checks"]["ever_one"], "unreachable");
        // a process that also serves the API reports it and stays ready (jobs simply stay due)
        let (code, body) = readyz(State(state(Some(unreachable), false).await)).await;
        assert_eq!(
            (code, body.0["checks"]["ever_one"].as_str()),
            (StatusCode::OK, Some("unreachable"))
        );
    }

    #[test]
    fn glitchtip_options_tag_the_role_and_never_send_pii() {
        let o = glitchtip_options("worker", "dev");
        assert!(!o.send_default_pii);
        assert_eq!(o.environment.as_deref(), Some("dev"));
        let send = o
            .before_send
            .as_ref()
            .map(|f| f(sentry::protocol::Event::default()));
        assert_eq!(
            send.flatten()
                .and_then(|e| e.tags.get("role").cloned())
                .as_deref(),
            Some("worker")
        );
    }
}
