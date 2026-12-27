// SPDX-License-Identifier: Apache-2.0
//! `ever-ops-admin` — the Ever Ops maintenance tool (ships in every server image, where it also answers to its old
//! name, `ever-ops-cli`).
//!
//! - `migrate [--i-have-a-backup]` — applies pending migrations as `ever_ops_owner`
//!   (`EVER_OPS_MIGRATE_DATABASE_URL`); refuses on a database that already holds data unless a
//!   backup is confirmed. A fresh database needs no confirmation.
//! - `status` — applied / pending migrations.
//! - `seed --set selfhost --owner-email …` — reference data plus the agency running a self-hosted
//!   instance as its one provider; the owner becomes provider owner and Ever Ops staff
//!   (deployment-spec §11 first run). `seed --set platform` — reference data only.
//!   `seed --set sample-agency --owner-email …` — reference data plus Sample Agency, a made-up agency
//!   for local and demo use (data-model §9 items 0–11).
//!   `seed --set demo` — Sample Agency + the dev demo scenario (data-model §9 item 12; dev only).
//!   `seed --set scale [--factor F]` — the load-test corpus (testing-strategy §3.5).
//!   The SQL sets are deterministic and idempotent (`ever_ops_db::seeds`).
//! - `healthcheck [--url …]` — exits 0 when `/healthz` answers 200 (container health checks).
//! - `openapi` — prints `/v1/openapi.json` for `EVER_OPS_MODE` / `EVER_OPS_FLAGS` (M9 input).
//! - `glitchtip-test` — sends one test event to `EVER_OPS_GLITCHTIP_DSN` ("a test error
//!   reaches GlitchTip").
//! - `ever-now link-workspace --provider <slug>` — links a provider's Ever Now seller workspace with the
//!   credential in `EVER_OPS_EVER_NOW_WORKSPACE_CREDENTIAL` (never an argument: it would sit in the shell
//!   history) and registers this instance's webhook endpoint on Ever Now for every event Ever Ops consumes;
//!   `--replace <old workspace id>` moves the provider off the workspace Ever Ops holds (its listings move
//!   with the link and wait for their accounts on the new one; now-sync-spec §6.3).
//!   `ever-now adopt --provider <slug>` links the accounts the workspace already holds on Ever Now (handle =
//!   slug) without writing anything there;
//!   `ever-now read-listings [--provider <slug>]` reads the linked accounts' listings into the price mirror;
//!   `ever-now catch-up` replays the linked workspaces' events once; `ever-now sales [--state …]` lists the
//!   newest sales; `ever-now activation-link --slot <id>` prints a fresh activation link for a sale
//!   (docs/specs/now-sync-spec.md).

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use ever_ops_core::env::Env;
use ever_ops_core::roles::Mode;
use ever_ops_db::BackupAck;

#[derive(Debug, Parser)]
#[command(name = "ever-ops-admin", version = ever_ops_core::BUILD_SHA, about = "Ever Ops maintenance tool")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SeedSet {
    /// Reference data + one provider = the agency running this self-hosted instance (owner = staff).
    Selfhost,
    /// Reference data only (categories, blocked trial domains, tax, tiers, SLAs, flags, settings, legal).
    Platform,
    /// Reference data + Sample Agency, a made-up agency for local and demo use (needs --owner-email).
    SampleAgency,
    /// Sample Agency + the dev demo scenario (dev and local only).
    Demo,
    /// Reference data + the load-test corpus (--factor 1.0 = the full testing-strategy §3.5 size).
    Scale,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Apply pending migrations (EVER_OPS_MIGRATE_DATABASE_URL, role ever_ops_owner).
    Migrate {
        /// Confirm that a restorable backup of this database exists.
        #[arg(long)]
        i_have_a_backup: bool,
    },
    /// Show applied and pending migrations.
    Status,
    /// Insert seed data (idempotent upserts; EVER_OPS_WORKER_DATABASE_URL).
    Seed {
        /// Which seed set.
        #[arg(long, value_enum)]
        set: SeedSet,
        /// The first owner's e-mail (selfhost).
        #[arg(long, env = "EVER_OPS_SEED_OWNER_EMAIL")]
        owner_email: Option<String>,
        /// The agency's slug (selfhost).
        #[arg(long, env = "EVER_OPS_SEED_PROVIDER_SLUG", default_value = "my-agency")]
        provider_slug: String,
        /// The agency's display name (selfhost).
        #[arg(long, env = "EVER_OPS_SEED_PROVIDER_NAME", default_value = "My Agency")]
        provider_name: String,
        /// The scale corpus size (scale).
        #[arg(long, env = "EVER_OPS_SEED_SCALE_FACTOR", default_value_t = 1.0)]
        factor: f64,
    },
    /// Exit 0 when /healthz answers 200.
    Healthcheck {
        /// The URL to probe.
        #[arg(long, default_value = "http://127.0.0.1:8080/healthz")]
        url: String,
    },
    /// Print the OpenAPI document for EVER_OPS_MODE / EVER_OPS_FLAGS.
    Openapi,
    /// Send one test event to EVER_OPS_GLITCHTIP_DSN.
    GlitchtipTest,
    /// Ever Now: the seller workspace link and purchases in (docs/specs/now-sync-spec.md).
    EverNow {
        #[command(subcommand)]
        action: EverNowAction,
    },
    /// Import a provider roster (humans, agents, teams) and its agents' releases (EVER_OPS_WORKER_DATABASE_URL).
    ImportProviderRoster {
        /// The roster file (`ever-ops.roster/1`).
        #[arg(required_unless_present = "builtin", conflicts_with = "builtin")]
        file: Option<PathBuf>,
        /// A roster shipped with this binary (`sample-agency`: a made-up agency for local and demo use).
        #[arg(long)]
        builtin: Option<String>,
        /// The agents registry directory (`registry.json` + `manifests/<slug>/agent.lock.json`).
        #[arg(long, env = "EVER_OPS_AGENTS_REGISTRY")]
        registry: Option<PathBuf>,
        /// The sign-in e-mail of the roster's owner (required when the provider does not exist yet).
        #[arg(long, env = "EVER_OPS_SEED_OWNER_EMAIL")]
        owner_email: Option<String>,
        /// Run everything, report, then roll back.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
enum EverNowAction {
    /// Link a provider's seller workspace (credential from EVER_OPS_EVER_NOW_WORKSPACE_CREDENTIAL) and register
    /// this instance's webhook endpoint on Ever Now. Needs EVER_OPS_EVER_NOW_URL, EVER_OPS_CONNECTORS_KEK,
    /// EVER_OPS_PUBLIC_URL (and EVER_OPS_HOOKS_URL when the hooks host differs).
    LinkWorkspace {
        /// The provider's slug.
        #[arg(long)]
        provider: String,
        /// The workspace id (default: the one the credential acts for).
        #[arg(long)]
        workspace: Option<String>,
        /// The workspace this link replaces (its id as Ever Ops holds it): the provider's listings there move to
        /// the new workspace, in the link's transaction, and wait for their accounts (`ever-now adopt` attaches
        /// them); the move is audited. Refused while sales from that workspace are still open. Nothing is deleted
        /// and nothing is written to Ever Now. Run again once done, it moves nothing.
        #[arg(long)]
        replace: Option<String>,
    },
    /// Link the accounts the provider's workspace already holds on Ever Now to its agents, teams and people
    /// (handle = slug). Nothing is created or written on Ever Now.
    Adopt {
        /// The provider's slug.
        #[arg(long)]
        provider: String,
    },
    /// Read the linked accounts' listings (rate, hour blocks, paused or selling) from Ever Now into the price
    /// mirror. Read only; the worker does this hourly and on every `listing.updated`.
    ReadListings {
        /// One provider's slug (default: every provider with a linked workspace).
        #[arg(long)]
        provider: Option<String>,
    },
    /// Replay every linked workspace's events once from its cursor (the worker does this on a timer).
    CatchUp,
    /// List the newest Ever Now sales and what became of them.
    Sales {
        /// `pending` | `imported` | `unmatched` | `ignored`.
        #[arg(long)]
        state: Option<String>,
    },
    /// Print a fresh activation link for a sale whose buyer has not activated yet (EVER_OPS_PUBLIC_URL).
    ActivationLink {
        /// Ever Now's slot id.
        #[arg(long)]
        slot: String,
    },
}

/// Rosters shipped with the binary (`--builtin`).
const BUILTIN_ROSTERS: [(&str, &str); 1] = [(
    "sample-agency",
    include_str!("../rosters/sample-agency.toml"),
)];

fn out(line: &str) {
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "cannot start the async runtime: {err}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(cli.command)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "ever-ops-admin: {err:#}");
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::too_many_lines, reason = "one match arm per subcommand")]
async fn run(command: Command) -> Result<()> {
    let env = Env::process();
    match command {
        Command::Migrate { i_have_a_backup } => {
            let url = env.required("EVER_OPS_MIGRATE_DATABASE_URL")?;
            let pool = ever_ops_db::connect(&url, 1, "ever-ops:migrate").await?;
            let ack = if i_have_a_backup {
                BackupAck::Confirmed
            } else {
                BackupAck::None
            };
            let report = ever_ops_db::migrate(&pool, ack).await?;
            if report.applied_now.is_empty() {
                out("migrate: nothing to apply (schema at head)");
            } else {
                out(&format!(
                    "migrate: applied {} migration(s) {:?}{}",
                    report.applied_now.len(),
                    report.applied_now,
                    if report.fresh {
                        " to a fresh database"
                    } else {
                        ""
                    }
                ));
            }
        }
        Command::Status => {
            let url = match env.optional("EVER_OPS_MIGRATE_DATABASE_URL")? {
                Some(url) => url,
                None => env.required("EVER_OPS_WORKER_DATABASE_URL")?,
            };
            let pool = ever_ops_db::connect(&url, 1, "ever-ops:status").await?;
            let status = ever_ops_db::schema_status(&pool).await?;
            out(&format!(
                "applied: {:?}\npending: {:?}",
                status.applied, status.pending
            ));
        }
        Command::Seed {
            set,
            owner_email,
            provider_slug,
            provider_name,
            factor,
        } => {
            let url = env.required("EVER_OPS_WORKER_DATABASE_URL")?;
            let pool = ever_ops_db::connect(&url, 1, "ever-ops:seed").await?;
            seed(
                &pool,
                set,
                owner_email.as_deref(),
                &provider_slug,
                &provider_name,
                factor,
            )
            .await?;
        }
        Command::Healthcheck { url } => {
            let res = reqwest::Client::new()
                .get(&url)
                .timeout(std::time::Duration::from_secs(5))
                .send()
                .await
                .with_context(|| format!("GET {url}"))?;
            if !res.status().is_success() {
                bail!("GET {url} answered {}", res.status());
            }
            out("healthy");
        }
        Command::Openapi => {
            let mode: Mode = env.parse_or("EVER_OPS_MODE", Mode::Selfhost)?;
            let host = ever_ops_plugin_host::Host::from_env(&env, mode)?;
            out(&serde_json::to_string_pretty(
                &ever_ops_api::openapi_document(&host),
            )?);
        }
        Command::GlitchtipTest => {
            let dsn = env.required("EVER_OPS_GLITCHTIP_DSN")?;
            let guard = sentry::init((dsn, glitchtip_options()));
            let id = sentry::capture_message(
                &format!("ever-ops glitchtip-test {}", ever_ops_core::BUILD_SHA),
                sentry::Level::Error,
            );
            let flushed = guard.flush(Some(std::time::Duration::from_secs(10)));
            if !flushed {
                bail!("the test event was not delivered within 10 s");
            }
            out(&format!("sent test event {id}"));
        }
        Command::EverNow { action } => ever_now(&env, action).await?,
        Command::ImportProviderRoster {
            file,
            builtin,
            registry,
            owner_email,
            dry_run,
        } => {
            let url = env.required("EVER_OPS_WORKER_DATABASE_URL")?;
            import_roster(&url, file, builtin, registry, owner_email, dry_run).await?;
        }
    }
    Ok(())
}

fn read_back_line(provider: &str, read: &ever_ops_domain_catalog::evernow::ReadBack) -> String {
    let mut lines = vec![format!(
        "{provider}: {} listing(s) read, {} mirror(s) changed",
        read.read, read.changed
    )];
    if !read.no_listing.is_empty() {
        lines.push(format!("  no listing yet: {}", read.no_listing.join(", ")));
    }
    lines.extend(
        read.failed
            .iter()
            .map(|(handle, why)| format!("  {handle}: {why}")),
    );
    if read.stopped {
        lines.push(
            "  stopped: Ever Now did not answer; the remaining accounts wait for the next read"
                .to_owned(),
        );
    }
    lines.join(
        "
",
    )
}

/// Whether a read-back is a failure for whoever ran the command: Ever Now did not answer, or accounts were asked
/// and not one listing came back.
fn read_back_failed(read: &ever_ops_domain_catalog::evernow::ReadBack) -> bool {
    read.stopped || (read.read == 0 && !read.failed.is_empty())
}

/// How this instance reaches Ever Now: its URL and the key the workspace credentials are sealed under.
fn ever_now_settings<S: ever_ops_core::env::Source>(
    env: &Env<S>,
) -> Result<(String, ever_ops_domain_catalog::evernow::EverNowSettings)> {
    let base = env.required("EVER_OPS_EVER_NOW_URL")?;
    let kek = ever_ops_auth::sealed::SealKey::parse(&env.required("EVER_OPS_CONNECTORS_KEK")?)
        .map_err(|e| anyhow::anyhow!("EVER_OPS_CONNECTORS_KEK: {e}"))?;
    let instance_url = env.required("EVER_OPS_PUBLIC_URL")?;
    Ok((
        base,
        ever_ops_domain_catalog::evernow::EverNowSettings { kek, instance_url },
    ))
}

#[allow(clippy::too_many_lines, reason = "one match arm per subcommand")]
async fn ever_now<S: ever_ops_core::env::Source>(
    env: &Env<S>,
    action: EverNowAction,
) -> Result<()> {
    use ever_ops_domain_catalog::evernow as link;
    use ever_ops_domain_engagements::purchases;
    use ever_ops_evernow_api::SellerWorkspaceApi as _;
    let url = env.required("EVER_OPS_WORKER_DATABASE_URL")?;
    let pool = ever_ops_db::connect(&url, 2, "ever-ops:ever-now").await?;
    match action {
        EverNowAction::LinkWorkspace {
            provider,
            workspace,
            replace,
        } => {
            let (base, settings) = ever_now_settings(env)?;
            let credential = env.required("EVER_OPS_EVER_NOW_WORKSPACE_CREDENTIAL")?;
            let hooks_url = match env.optional("EVER_OPS_HOOKS_URL")? {
                Some(u) => u,
                None => settings.instance_url.clone(),
            };
            let id: Option<uuid::Uuid> = sqlx::query_scalar(
                "SELECT id FROM providers WHERE slug = $1::citext AND archived_at IS NULL",
            )
            .bind(&provider)
            .fetch_optional(&pool)
            .await?;
            let Some(id) = id else {
                bail!("no provider `{provider}`");
            };
            let api = ever_ops_plugin_evernow::EverNowHttp::new(&base, &credential)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let workspace_ref = match workspace {
                Some(w) => w,
                None => {
                    api.workspace()
                        .await
                        .map_err(|e| anyhow::anyhow!("reading the workspace: {e}"))?
                        .id
                }
            };
            let input = link::LinkWorkspace {
                workspace_ref,
                credential,
            };
            let plan = {
                let mut conn = pool.acquire().await?;
                link::link_plan(&mut conn, id, &input.workspace_ref, replace.as_deref())
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))?
            };
            let remote = link::link_remote(&api, plan, &hooks_url, &input)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let scope = ever_ops_core::principal::TenantScope {
                org_ids: Vec::new(),
                provider_ids: vec![id],
            };
            // the link, the listings' move and its audit row are one transaction (link_store)
            let mut tx = ever_ops_db::tenant_tx(&pool, &scope).await?;
            let (linked, replaced) =
                link::link_store(&mut tx, id, None, &settings.kek, &input, remote)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            tx.commit().await?;
            let new = linked.workspace_ref.as_deref().unwrap_or("?");
            out(&format!(
                "linked: provider {provider} ↔ workspace {new} ({}); webhook {}",
                linked.name.as_deref().unwrap_or("?"),
                linked.webhook_url.as_deref().unwrap_or("?"),
            ));
            match (&replaced, &replace) {
                (Some(r), _) => out(&format!(
                    "replaced: workspace {} → {new}; {} listing(s) moved{} (audited as ever_now.workspace_replaced); \
                     nothing on {} was deleted or changed",
                    r.workspace_ref,
                    r.moved.len(),
                    if r.moved.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " ({})",
                            r.moved
                                .iter()
                                .map(|m| m.handle.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    },
                    r.workspace_ref,
                )),
                (None, Some(old)) => out(&format!(
                    "nothing to replace: the provider is on {new} already and nothing is listed on {old} \
                     (nothing moved, nothing audited)"
                )),
                (None, None) => {}
            }
            let waiting = {
                let mut conn = pool.acquire().await?;
                link::awaiting_account(&mut conn, id).await?
            };
            if !waiting.is_empty() {
                out(&format!(
                    "{} listing(s) wait for their account on this workspace: {}\nrun `ever-ops-admin ever-now adopt \
                     --provider {provider}` to attach the accounts Ever Now holds for them",
                    waiting.len(),
                    waiting.join(", "),
                ));
            }
            // what purchases need from the credential: the replay and the buyer's contact
            let has = |s: &str| linked.scopes.iter().any(|x| x == s);
            if !(has("events.read") || has("webhooks.write")) {
                out(
                    "warning: the credential has neither events.read nor webhooks.write — missed deliveries cannot be caught up",
                );
            }
            if !has("payouts.read") {
                out(
                    "warning: the credential lacks payouts.read — the buyer's e-mail cannot be read, so no activation e-mail is sent (issue links with `ever-now activation-link`)",
                );
            }
        }
        EverNowAction::Adopt { provider } => {
            let (base, settings) = ever_now_settings(env)?;
            let id: Option<uuid::Uuid> = sqlx::query_scalar(
                "SELECT id FROM providers WHERE slug = $1::citext AND archived_at IS NULL",
            )
            .bind(&provider)
            .fetch_optional(&pool)
            .await?;
            let Some(id) = id else {
                bail!("no provider `{provider}`");
            };
            let at = base.clone();
            let connect = move |credential: &str| -> Result<
                Box<dyn ever_ops_evernow_api::SellerWorkspaceApi>,
                ever_ops_evernow_api::EverNowError,
            > {
                Ok(Box::new(ever_ops_plugin_evernow::EverNowHttp::new(
                    &at, credential,
                )?))
            };
            let done = link::adopt(&pool, &settings, &connect, id, &base)
                .await
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            out(&format!(
                "linked now: {}\nlinked before: {}\nno such agent, team or person at {provider} (left alone): {}",
                done.linked.join(", "),
                done.already.join(", "),
                done.unmatched.join(", "),
            ));
            if !done.conflicts.is_empty() {
                out(&format!(
                    "NOT linked — another link already holds the handle, the account or the profile (a closed \
                     link, another account of the same profile, another provider): {}",
                    done.conflicts.join(", "),
                ));
            }
            // every price Ever Ops shows comes from Ever Now: read the adopted accounts' listings right away
            let read = link::read_back(&pool, &settings, &connect, id)
                .await
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            out(&read_back_line(&provider, &read));
            if read_back_failed(&read) || !done.conflicts.is_empty() {
                bail!("adopt finished with problems (see above)");
            }
        }
        EverNowAction::ReadListings { provider } => {
            let (base, settings) = ever_now_settings(env)?;
            let connect = move |credential: &str| -> Result<
                Box<dyn ever_ops_evernow_api::SellerWorkspaceApi>,
                ever_ops_evernow_api::EverNowError,
            > {
                Ok(Box::new(ever_ops_plugin_evernow::EverNowHttp::new(
                    &base, credential,
                )?))
            };
            let providers: Vec<(uuid::Uuid, String)> = sqlx::query_as(
                "SELECT id, slug::text FROM providers WHERE ever_now_workspace_ref IS NOT NULL AND archived_at IS NULL \
                   AND ($1::text IS NULL OR slug = $1::citext) ORDER BY slug",
            )
            .bind(&provider)
            .fetch_all(&pool)
            .await?;
            if providers.is_empty() {
                bail!("no provider with a linked seller workspace");
            }
            let mut failed = false;
            for (id, slug) in providers {
                match link::read_back(&pool, &settings, &connect, id).await {
                    Ok(read) => {
                        out(&read_back_line(&slug, &read));
                        failed |= read_back_failed(&read);
                    }
                    Err(e) => {
                        out(&format!("{slug}: {e:?}"));
                        failed = true;
                    }
                }
            }
            if failed {
                bail!("the read-back failed for at least one provider (see above)");
            }
        }
        EverNowAction::CatchUp => {
            let (base, settings) = ever_now_settings(env)?;
            let connect = move |credential: &str| -> Result<
                Box<dyn ever_ops_evernow_api::SellerWorkspaceApi>,
                ever_ops_evernow_api::EverNowError,
            > {
                Ok(Box::new(ever_ops_plugin_evernow::EverNowHttp::new(
                    &base, credential,
                )?))
            };
            let mut failed = false;
            for provider in purchases::linked_providers(&pool).await? {
                match purchases::catch_up(
                    &pool,
                    &settings,
                    &connect,
                    provider,
                    25,
                    std::time::Duration::from_mins(1),
                )
                .await
                {
                    Ok(done) => out(&format!(
                        "provider {provider}: {} event(s) read, {} new (the worker applies them)",
                        done.read, done.stored
                    )),
                    Err(e) => {
                        out(&format!("provider {provider}: {e:?}"));
                        failed = true;
                    }
                }
            }
            if failed {
                bail!("the catch-up failed for at least one provider (see above)");
            }
        }
        EverNowAction::Sales { state } => {
            let mut conn = pool.acquire().await?;
            let list = purchases::sales(&mut conn, None, &purchases::SaleFilter { state })
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            for s in &list {
                out(&format!(
                    "{}  {:<9}  {:<24}  {}  {}",
                    s.slot_id,
                    s.state,
                    s.seller_handle.as_deref().unwrap_or("-"),
                    s.engagement_code.as_deref().unwrap_or("-"),
                    s.problem.as_deref().unwrap_or(""),
                ));
            }
            out(&format!("{} sale(s)", list.len()));
        }
        EverNowAction::ActivationLink { slot } => {
            let public_url = env.required("EVER_OPS_PUBLIC_URL")?;
            match purchases::issue_activation_link(&pool, &public_url, &slot, None).await? {
                Some(link) => out(&link),
                None => bail!(
                    "sale `{slot}` has nothing to activate (unknown, cancelled, or its organization is claimed already)"
                ),
            }
        }
    }
    Ok(())
}

async fn seed(
    pool: &sqlx::PgPool,
    set: SeedSet,
    owner_email: Option<&str>,
    provider_slug: &str,
    provider_name: &str,
    factor: f64,
) -> Result<()> {
    use ever_ops_db::seeds::{self, SeedOptions};
    let options = SeedOptions {
        owner_email: owner_email.map(str::to_owned),
        scale_factor: factor,
    };
    let sql_set = match set {
        SeedSet::Selfhost | SeedSet::Platform => seeds::SeedSet::Platform,
        SeedSet::SampleAgency => {
            if owner_email.is_none() {
                bail!(
                    "--owner-email (or EVER_OPS_SEED_OWNER_EMAIL) is required for --set sample-agency"
                );
            }
            seeds::SeedSet::SampleAgency
        }
        SeedSet::Demo => seeds::SeedSet::Demo,
        SeedSet::Scale => {
            if !(factor > 0.0 && factor <= 4.0) {
                bail!("--factor must be in (0, 4]");
            }
            seeds::SeedSet::Scale
        }
    };
    seeds::apply(pool, sql_set, &options).await?;
    match set {
        SeedSet::Selfhost => {
            let Some(email) = owner_email else {
                bail!(
                    "--owner-email (or EVER_OPS_SEED_OWNER_EMAIL) is required for --set selfhost"
                );
            };
            let mut tx = pool.begin().await?;
            let owner = ever_ops_domain_identities::ensure_user(&mut tx, email, "Owner").await?;
            let provider = ever_ops_domain_providers::upsert_with_owner(
                &mut tx,
                &ever_ops_domain_providers::NewProvider {
                    slug: provider_slug,
                    display_name: provider_name,
                    legal_name: provider_name,
                    country: "US",
                    website_url: "https://example.com",
                    contact_email: email,
                    onboarding_source: "self_host",
                    integrates_via: "direct_only",
                    owner_user_id: owner,
                },
            )
            .await?;
            let granted = ever_ops_domain_identities::grant_all_staff_scopes(
                &mut tx,
                owner,
                "self-host owner",
            )
            .await?;
            tx.commit().await?;
            out(&format!(
                "seed selfhost: provider {provider_slug} ({provider}) owned by {email}; {granted} staff scope(s) granted"
            ));
        }
        SeedSet::Platform => out("seed platform: reference data"),
        SeedSet::SampleAgency => {
            out("seed sample-agency: provider sample-agency, 8 people, 25 agents, 5 teams");
        }
        SeedSet::Demo => {
            out(
                "seed demo: sample-agency + demo-agency, orgs acme-demo / globex-demo, a week of metering and money",
            );
        }
        SeedSet::Scale => out(&format!("seed scale: factor {factor}")),
    }
    Ok(())
}

async fn import_roster(
    url: &str,
    file: Option<PathBuf>,
    builtin: Option<String>,
    registry: Option<PathBuf>,
    owner_email: Option<String>,
    dry_run: bool,
) -> Result<()> {
    use ever_ops_domain_catalog::roster;
    let text = match (&file, &builtin) {
        (Some(path), _) => {
            std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?
        }
        (None, Some(name)) => BUILTIN_ROSTERS
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| (*t).to_owned())
            .with_context(|| format!("no builtin roster `{name}` (known: sample-agency)"))?,
        (None, None) => bail!("name a roster file or --builtin"),
    };
    let parsed = roster::parse(&text)?;
    let releases = match &registry {
        Some(dir) => roster::read_registry_dir(dir)?,
        None => Vec::new(),
    };
    let pool = ever_ops_db::connect(url, 1, "ever-ops:import").await?;
    let report = roster::import(
        &pool,
        &parsed,
        &roster::ImportOptions {
            owner_email,
            releases,
        },
        dry_run,
    )
    .await?;
    out(&serde_json::to_string_pretty(&serde_json::json!({
        "dry_run": dry_run,
        "changed": report.changed(),
        "report": report,
    }))?);
    Ok(())
}

/// Sentry-protocol client options for GlitchTip: release = build sha, no default PII.
fn glitchtip_options() -> sentry::ClientOptions {
    let mut options = sentry::ClientOptions::default();
    options.release = Some(ever_ops_core::BUILD_SHA.into());
    options.send_default_pii = false;
    options
}
