// SPDX-License-Identifier: Apache-2.0
//! `connector-fake` — the buyer's tools (Linear only) as one local HTTP double, for e2e runs: the gateway calls it as
//! it would call Linear, and a test tells it to send signed webhooks to the gateway. In memory; never a service.
//!
//! ```text
//! connector-fake --listen 127.0.0.1:18091
//! ```

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command-line test double: it prints its listen address and its errors"
)]

use std::net::SocketAddr;
use std::process::ExitCode;

use ever_ops_plugin_connector_fake::{Fake, router};

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("connector-fake --listen <addr>");
        return ExitCode::SUCCESS;
    }
    let listen = args
        .windows(2)
        .find(|w| w[0] == "--listen")
        .map_or_else(|| "127.0.0.1:18091".to_owned(), |w| w[1].clone());
    let Ok(addr) = listen.parse::<SocketAddr>() else {
        eprintln!("connector-fake: --listen {listen} is not an address");
        return ExitCode::FAILURE;
    };
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("connector-fake: bind {addr}: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("connector-fake listening on http://{addr}");
    if let Err(e) = axum::serve(listener, router(Fake::default())).await {
        eprintln!("connector-fake: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
