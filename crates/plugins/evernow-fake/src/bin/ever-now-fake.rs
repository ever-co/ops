// SPDX-License-Identifier: Apache-2.0
//! `ever-now-fake` — Ever Now's seller-workspace API in one process, for local stacks
//! and e2e runs. In-memory: a restart forgets everything.
//!
//! ```text
//! ever-now-fake --listen 127.0.0.1:18090 [--public-url http://127.0.0.1:18090]
//!               [--workspace "Sample Agency"[:seller_of_record|own]]…
//! ```
//! Each `--workspace` opens one workspace at start and prints `workspace <id> credential <token>` (a
//! test credential, like a console mint). More can be opened with `POST /_console/workspaces`.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command-line test double: it prints its listen address, the credentials it minted and its errors"
)]

use std::net::SocketAddr;
use std::process::ExitCode;

use ever_ops_plugin_evernow_fake::server::{FakeEverNow, SCOPES};

fn arg(args: &[String], name: &str) -> Vec<String> {
    args.windows(2)
        .filter(|w| w[0] == name)
        .map(|w| w[1].clone())
        .collect()
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "ever-now-fake --listen <addr> [--public-url <url>] [--workspace <name>[:payee]]…"
        );
        return ExitCode::SUCCESS;
    }
    let listen = arg(&args, "--listen")
        .pop()
        .unwrap_or_else(|| "127.0.0.1:18090".to_owned());
    let Ok(addr) = listen.parse::<SocketAddr>() else {
        eprintln!("ever-now-fake: --listen {listen} is not an address");
        return ExitCode::FAILURE;
    };
    let public = arg(&args, "--public-url")
        .pop()
        .unwrap_or_else(|| format!("http://{addr}"));
    let fake = FakeEverNow::new(&public);
    for w in arg(&args, "--workspace") {
        let (name, payee) = w
            .split_once(':')
            .unwrap_or((w.as_str(), "seller_of_record"));
        let (id, credential) = fake.open_workspace(name, payee, &SCOPES);
        println!("workspace {id} credential {credential} name {name}");
    }
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("ever-now-fake: bind {addr}: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("ever-now-fake listening on http://{addr} (profiles at {public}/<handle>)");
    if let Err(e) = axum::serve(listener, fake.router()).await {
        eprintln!("ever-now-fake: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
