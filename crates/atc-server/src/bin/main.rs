use std::process::ExitCode;

use atc_server::{build_router, config::ServerConfig, serve};
use tokio::net::TcpListener;
use tracing::level_filters::LevelFilter;

fn max_log_level() -> LevelFilter {
    std::env::var("RUST_LOG")
        .ok()
        .and_then(|value| value.trim().parse::<LevelFilter>().ok())
        .unwrap_or(LevelFilter::INFO)
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_max_level(max_log_level())
        .init();

    if let Err(err) = run().await {
        tracing::error!("{err}");
        eprintln!("Error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn run() -> Result<(), String> {
    let config = ServerConfig::from_file("server.toml")
        .map_err(|err| format!("load server config from server.toml: {err}"))?;
    let bind_address = config.bind_address.clone();
    let (router, _state) = build_router(config);

    let listener = TcpListener::bind(&bind_address)
        .await
        .map_err(|err| format!("bind server listener on {bind_address}: {err}"))?;
    tracing::info!("atc-server listening on {bind_address}");

    serve(listener, router)
        .await
        .map_err(|err| format!("run axum server: {err}"))
}
