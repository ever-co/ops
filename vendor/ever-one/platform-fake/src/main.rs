//! `ever-one-platform-fake` — run `platform-fake` on its own (spec 014 decision 19).
//!
//! ```text
//! ever-one-platform-fake [--bind 127.0.0.1:9443] [--config fake.json] [--allow-remote]
//! ```
//!
//! A test double: no TLS, the caller comes from `X-Ever-Fake-Caller`, state lives in memory.

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "ever-one-platform-fake",
    version,
    about = "The Ever platform API in memory (a test double)"
)]
struct Cli {
    /// Where to listen (loopback unless --allow-remote).
    #[arg(long, default_value = "127.0.0.1:9443")]
    bind: SocketAddr,
    /// A JSON `FakeConfig` (callers, platform targets, default policy, boot delay, …).
    #[arg(long)]
    config: Option<PathBuf>,
    /// Allow a non-loopback address (a shared CI service container, never production).
    #[arg(long)]
    allow_remote: bool,
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let config = match &cli.config {
        Some(path) => {
            serde_json::from_slice(&std::fs::read(path)?).map_err(std::io::Error::other)?
        }
        None => ever_one_platform_fake::FakeConfig::default(),
    };
    ever_one_platform_fake::serve(config, cli.bind, cli.allow_remote).await
}
