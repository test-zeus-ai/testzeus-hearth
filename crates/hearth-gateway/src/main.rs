//! hearth-gateway: the one URL runners and people use. Stateless; every replica serves every
//! session because all shared state is in Redis.

mod allocate;
mod api;
mod auth;
mod error;
mod metrics;
mod playwright;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use clap::Parser;
use hearth_core::storage::{StorageConfig, open};
use hearth_core::store::Store;
use hearth_core::telemetry;
use object_store::ObjectStore;

#[derive(Debug, Parser)]
#[command(name = "hearth-gateway", version)]
struct Cli {
    #[arg(long, env = "HEARTH_LISTEN", default_value = "0.0.0.0:8080")]
    listen: String,
    #[arg(long, env = "HEARTH_REDIS_URL")]
    redis_url: String,
    #[arg(long, env = "HEARTH_REDIS_PREFIX", default_value = "hearth")]
    redis_prefix: String,
    /// How long to keep serving open sessions after SIGTERM.
    #[arg(long, env = "HEARTH_DRAIN_SECS", default_value_t = 3600)]
    drain_secs: u64,
    #[command(flatten)]
    storage: StorageConfig,
}

#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub objects: Option<Arc<dyn ObjectStore>>,
    pub metrics: metrics::Metrics,
}

#[tokio::main]
async fn main() -> Result<()> {
    telemetry::init("hearth-gateway");
    let cli = Cli::parse();
    let state = AppState {
        store: Store::connect(&cli.redis_url, &cli.redis_prefix).await?,
        objects: open(&cli.storage)?,
        metrics: metrics::Metrics::new(),
    };
    let app = router(state);
    let listener = tokio::net::TcpListener::bind(&cli.listen).await?;
    tracing::info!(listen = %cli.listen, "gateway listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(Duration::from_secs(cli.drain_secs)))
        .await?;
    Ok(())
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(ready))
        .route(
            "/metrics",
            get(|State(s): State<AppState>| async move { s.metrics.encode() }),
        )
        .route("/playwright/{engine}", get(playwright::connect))
        .route("/api/me", get(api::me))
        .route("/api/pools", get(api::pools))
        .route("/api/sessions", get(api::sessions))
        .route("/api/sessions/{id}", get(api::session))
        .route("/api/sessions/{id}/artifacts/{name}", get(api::artifact))
        .with_state(state)
}

async fn ready(State(s): State<AppState>) -> impl IntoResponse {
    match s.store.ping().await {
        Ok(()) => (StatusCode::OK, "ready"),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "redis unreachable"),
    }
}

/// Stops accepting new connections on SIGTERM. Open WebSockets are spliced in background tasks,
/// so they keep running; the process lingers up to `drain` for them before exiting.
async fn shutdown_signal(drain: Duration) {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("cannot listen for SIGTERM");
    tokio::select! {
        _ = term.recv() => {},
        _ = tokio::signal::ctrl_c() => {},
    }
    tracing::info!(
        drain_secs = drain.as_secs(),
        "shutting down; letting open sessions finish"
    );
    tokio::spawn(async move {
        tokio::time::sleep(drain).await;
        std::process::exit(0);
    });
}
