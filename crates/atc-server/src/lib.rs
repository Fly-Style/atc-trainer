//! atc-server — HTTP + WebSocket runtime for ATC Training sessions.

pub mod app;
pub mod auth;
pub mod commands;
pub mod config;
pub mod embedded;
pub mod error;
pub mod http;
pub mod logging;
pub mod phase;
pub mod scenario;
pub mod sessions;
pub mod sim;
pub mod ws;

pub use app::{build_router, AppState, ServerConfig};
pub use axum::Router;

/// Serves the ATC router on the provided TCP listener until shutdown or I/O error.
///
/// # Errors
///
/// Returns an error if the underlying TCP listener fails while serving connections.
pub async fn serve(listener: tokio::net::TcpListener, router: Router) -> std::io::Result<()> {
    axum::serve(listener, router).await
}
