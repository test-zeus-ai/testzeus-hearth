//! hearth-node: runs inside one browser pod and serves exactly one session.
//!
//! On start it brings up a virtual screen and the browser server for its protocol (Playwright's
//! server, or a WebDriver), then registers the pod as ready in Redis. The gateway claims the pod
//! and starts a session; the node records the screen while the client works, uploads the
//! artifacts when the session ends, and exits. The operator replaces the pod with a fresh one, so
//! nothing carries over between sessions.

mod artifacts;
mod display;
mod launch;
mod live;
mod playwright;
mod session;
mod webdriver;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use clap::Parser;
use hearth_core::auth::{constant_time_eq, random_token};
use hearth_core::model::{Engine, Protocol};
use hearth_core::store::{PodInfo, Store, now_ms};
use hearth_core::telemetry;
use object_store::ObjectStore;
use tokio::process::Child;
use tokio::sync::{Mutex, Notify};

/// Header the gateway uses to prove it may drive this pod.
pub const NODE_TOKEN_HEADER: &str = "x-hearth-node-token";

#[derive(Debug, Parser)]
#[command(name = "hearth-node", version)]
pub struct Cli {
    #[arg(long, env = "HEARTH_POD_NAME")]
    pod_name: String,
    #[arg(long, env = "HEARTH_POD_IP")]
    pod_ip: String,
    #[arg(long, env = "HEARTH_POOL")]
    pool: String,
    #[arg(long, env = "HEARTH_ENGINE")]
    engine: Engine,
    #[arg(long, env = "HEARTH_PROTOCOL", default_value = "playwright", value_parser = parse_protocol)]
    protocol: Protocol,
    #[arg(long, env = "HEARTH_REDIS_URL")]
    redis_url: String,
    #[arg(long, env = "HEARTH_REDIS_PREFIX", default_value = "hearth")]
    redis_prefix: String,
    #[arg(long, env = "HEARTH_NODE_PORT", default_value_t = 3000)]
    port: u16,
    /// Local port of the browser server (Playwright's server or the WebDriver).
    #[arg(long, env = "HEARTH_BACKEND_PORT", default_value_t = 3001)]
    backend_port: u16,
    /// Longest a session may run before the node ends it.
    #[arg(long, env = "HEARTH_MAX_SESSION_SECS", default_value_t = 3600)]
    max_session_secs: u64,
    /// A WebDriver session with no command for this long is ended.
    #[arg(long, env = "HEARTH_IDLE_TIMEOUT_SECS", default_value_t = 300)]
    idle_timeout_secs: u64,
    /// A claim that is not followed by a session within this time is dropped.
    #[arg(long, env = "HEARTH_CLAIM_TIMEOUT_SECS", default_value_t = 60)]
    claim_timeout_secs: u64,
    #[arg(long, env = "HEARTH_WORK_DIR", default_value = "/tmp/hearth")]
    work_dir: PathBuf,
    #[command(flatten)]
    display: display::DisplayConfig,
    #[command(flatten)]
    storage: hearth_core::storage::StorageConfig,
}

fn parse_protocol(s: &str) -> Result<Protocol, String> {
    match s {
        "playwright" => Ok(Protocol::Playwright),
        "webdriver" => Ok(Protocol::Webdriver),
        _ => Err(format!(
            "unknown protocol {s:?}; use playwright or webdriver"
        )),
    }
}

pub struct Node {
    pub cfg: Cli,
    pub store: Store,
    pub objects: Option<Arc<dyn ObjectStore>>,
    pub token: String,
    pub phase: Mutex<session::Phase>,
    pub active: Mutex<Option<session::Active>>,
    pub exit: Notify,
}

impl Node {
    /// True if the request carries this pod's token.
    pub fn authorized(&self, headers: &HeaderMap) -> bool {
        headers
            .get(NODE_TOKEN_HEADER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| constant_time_eq(t, &self.token))
    }
}

pub fn forbidden() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

#[tokio::main]
async fn main() -> Result<()> {
    telemetry::init("hearth-node");
    let cfg = Cli::parse();
    tokio::fs::create_dir_all(&cfg.work_dir).await?;
    let store = Store::connect(&cfg.redis_url, &cfg.redis_prefix).await?;
    let objects = hearth_core::storage::open(&cfg.storage)?;

    let _xvfb = display::start_xvfb(&cfg.display).await?;
    let _backend: Child = match cfg.protocol {
        Protocol::Playwright => playwright::start_server(&cfg).await?,
        Protocol::Webdriver => webdriver::start_driver(&cfg).await?,
    };

    let node = Arc::new(Node {
        token: random_token(24),
        cfg,
        store,
        objects,
        phase: Mutex::new(session::Phase::Idle),
        active: Mutex::new(None),
        exit: Notify::new(),
    });
    let app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/session/{id}", get(playwright::connect))
        .route("/wd/new/{id}", post(webdriver::new_session))
        .route("/wd/session/{id}", any(webdriver::command))
        .route("/wd/session/{id}/{*rest}", any(webdriver::command))
        .route("/stop", post(session::stop))
        .route("/live", get(live::mjpeg))
        .route("/control", get(live::control))
        .with_state(node.clone());
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", node.cfg.port)).await?;

    register(&node).await?;
    tracing::info!(pod = %node.cfg.pod_name, pool = %node.cfg.pool, protocol = %node.cfg.protocol, "ready for a session");
    tokio::spawn(heartbeat(node.clone()));
    tokio::spawn(on_sigterm(node.clone()));

    let shutdown = node.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move { shutdown.exit.notified().await })
        .await?;
    tracing::info!("node done");
    Ok(())
}

async fn register(node: &Node) -> Result<()> {
    node.store
        .register_pod(&PodInfo {
            name: node.cfg.pod_name.clone(),
            pool: node.cfg.pool.clone(),
            addr: format!("{}:{}", node.cfg.pod_ip, node.cfg.port),
            token: node.token.clone(),
            state: "ready".into(),
            session: None,
            heartbeat_ms: now_ms(),
        })
        .await
}

/// Keeps the pod's registration fresh, gives up a claim nobody used, and ends idle WebDriver
/// sessions.
async fn heartbeat(node: Arc<Node>) {
    let mut claimed_at: Option<u64> = None;
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let known = match node.store.heartbeat_pod(&node.cfg.pod_name).await {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!(error = %e, "heartbeat failed");
                continue;
            }
        };
        let phase = node.phase.lock().await.clone();
        if !known && phase == session::Phase::Idle {
            // Redis lost its state (a restart): offer this pod again.
            tracing::warn!("the farm forgot this pod; registering again");
            if let Err(e) = register(&node).await {
                tracing::warn!(error = %e, "registering again failed");
            }
            continue;
        }
        match phase {
            session::Phase::Serving(id) => {
                if session::idle_for(&node).await > node.cfg.idle_timeout_secs * 1000
                    && node.cfg.protocol == Protocol::Webdriver
                {
                    tracing::info!(session = %id, "no command for too long; ending the session");
                    webdriver::end_driver_session(&node).await;
                    session::finish(&node, Some("ended after no command for too long".into()))
                        .await;
                }
                continue;
            }
            session::Phase::Finished => continue,
            session::Phase::Idle => {}
        }
        let Ok(Some(pod)) = node.store.pod(&node.cfg.pod_name).await else {
            continue;
        };
        if pod.state != "leased" {
            continue;
        }
        let since = *claimed_at.get_or_insert_with(now_ms);
        if now_ms() - since > node.cfg.claim_timeout_secs * 1000 {
            let id = pod.session.unwrap_or_default();
            tracing::warn!(session = %id, "claimed but no session started; giving up");
            if session::begin(&node, &id, false).await.is_ok() {
                session::finish(&node, Some("the client never connected".into())).await;
            }
            return;
        }
    }
}

/// On SIGTERM an idle pod leaves at once; a pod with a session lets it finish.
async fn on_sigterm(node: Arc<Node>) {
    let Ok(mut sig) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    else {
        return;
    };
    sig.recv().await;
    let phase = node.phase.lock().await.clone();
    match phase {
        session::Phase::Idle => {
            let _ = node
                .store
                .retire_ready(&node.cfg.pool, &node.cfg.pod_name)
                .await;
            let _ = node
                .store
                .finish_pod(&node.cfg.pool, &node.cfg.pod_name)
                .await;
            tracing::info!("stopped while idle");
            node.exit.notify_one();
        }
        session::Phase::Serving(id) => {
            tracing::info!(session = %id, "stopping after the current session")
        }
        session::Phase::Finished => {}
    }
}
