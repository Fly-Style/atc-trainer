use std::process::ExitCode;

use atc_server::{build_router, config::ServerConfig};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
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

    axum::serve(listener, router)
        .await
        .map_err(|err| format!("run axum server: {err}"))
}
