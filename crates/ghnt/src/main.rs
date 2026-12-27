//! GHNT binary entrypoint.

mod adapters;
mod agents;
mod auth;
mod bench;
mod cli;
mod config;
mod demo;
mod icons;
mod jsonl;
mod mcp;
mod models;
mod otlp;
mod pricing;
mod proxy;
mod render;
mod server;
mod service;
mod store;
mod tui;

use clap::Parser;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_target(false)
        .init();

    let args = cli::Cli::parse();
    let code = cli::run(args).await;
    if code != 0 {
        std::process::exit(code);
    }
}
