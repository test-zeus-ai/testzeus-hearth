//! hearth-node: runs inside one browser pod and serves exactly one session.
//!
//! On start it brings up a virtual screen and the browser server for its protocol (Playwright's
//! server, or a WebDriver), then registers the pod as ready in Redis. The gateway claims the pod
//! and starts a session; the node records the screen while the client works, uploads the
//! artifacts when the session ends, and exits. The operator replaces the pod with a fresh one, so
//! nothing carries over between sessions.

pub mod display;
pub mod farm;
mod launch;
mod live;
mod playwright;
mod process;
pub mod session;
mod webdriver;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::serve::ListenerExt;
use clap::Parser;
use hearth_core::auth::{constant_time_eq, random_token};
use hearth_core::model::{Engine, Protocol};
use hearth_core::store::now_ms;
use hearth_core::telemetry;
use tokio::process::Child;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// How long answers still on their way may take once the session is over.
const LEAVE: Duration = Duration::from_secs(5);

/// Header the gateway uses to prove it may drive this pod.
pub const NODE_TOKEN_HEADER: &str = "x-hearth-node-token";

/// The node's settings, from flags or the pod's environment.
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
    /// The gateway; the pod reports to it and to nothing else.
    #[arg(long, env = "HEARTH_GATEWAY_URL")]
    gateway_url: String,
    /// This pod's own token, from the operator.
    #[arg(long, env = "HEARTH_POD_TOKEN", hide_env_values = true)]
    pod_token: String,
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
    /// The Chromium of CDP sessions, instead of the one Playwright installed.
    #[arg(long, env = "HEARTH_CHROMIUM_PATH")]
    chromium_path: Option<PathBuf>,
    #[command(flatten)]
    display: display::DisplayConfig,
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

/// One browser pod and the session it serves.
pub struct Node {
    pub cfg: Cli,
    pub farm: farm::Farm,
    pub token: String,
    pub phase: Mutex<session::Phase>,
    pub active: Mutex<Option<session::Active>>,
    /// Set once the session is over and recorded.
    pub exit: CancellationToken,
}

impl Node {
    pub fn new(cfg: Cli, farm: farm::Farm) -> Arc<Self> {
        Arc::new(Self {
            token: random_token(24),
            cfg,
            farm,
            phase: Mutex::new(session::Phase::Idle),
            active: Mutex::new(None),
            exit: CancellationToken::new(),
        })
    }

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

/// Runs the node until its session is over.
pub async fn run() -> Result<()> {
    telemetry::init("hearth-node");
    let cfg = Cli::parse();
    tokio::fs::create_dir_all(&cfg.work_dir).await?;
    let farm = farm::Farm::new(&cfg.gateway_url, &cfg.pod_token)?;
    // Nothing the browsers start may inherit the pod's token.
    // SAFETY: called before any other thread reads the environment.
    unsafe { std::env::remove_var("HEARTH_POD_TOKEN") };

    let _xvfb = display::start_xvfb(&cfg.display).await?;
    let _backend: Child = match cfg.protocol {
        Protocol::Playwright => playwright::start_server(&cfg).await?,
        Protocol::Webdriver => webdriver::start_driver(&cfg).await?,
    };

    let node = Node::new(cfg, farm);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", node.cfg.port)).await?;
    serve(node, listener).await
}

/// Offers the pod to the farm and serves its one session.
pub async fn serve(node: Arc<Node>, listener: tokio::net::TcpListener) -> Result<()> {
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

    register(&node).await?;
    tracing::info!(pod = %node.cfg.pod_name, pool = %node.cfg.pool, protocol = %node.cfg.protocol, "ready for a session");
    tokio::spawn(heartbeat(node.clone()));
    tokio::spawn(on_sigterm(node.clone()));

    // Commands and events are small messages; without this Nagle's algorithm can hold one back
    // until the peer acknowledges the previous one.
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    let server =
        axum::serve(listener, app).with_graceful_shutdown(node.exit.clone().cancelled_owned());
    tokio::select! {
        served = server => served?,
        // A command to a driver that hangs would otherwise keep the pod for good.
        () = async { node.exit.cancelled().await; tokio::time::sleep(LEAVE).await } => {
            tracing::warn!("leaving with a request still open")
        }
    }
    tracing::info!("node done");
    Ok(())
}

async fn register(node: &Node) -> Result<()> {
    let addr = format!("{}:{}", node.cfg.pod_ip, node.cfg.port);
    node.farm.register(&addr, &node.token).await
}

/// Keeps the pod's registration fresh, gives up a claim nobody used, and ends idle WebDriver
/// sessions.
async fn heartbeat(node: Arc<Node>) {
    let mut claimed_at: Option<u64> = None;
    let mut ending = false;
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let beat = match node.farm.heartbeat().await {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!(error = %e, "heartbeat failed");
                continue;
            }
        };
        let phase = node.phase.lock().await.clone();
        if !beat.known && phase == session::Phase::Idle {
            // Redis lost its state (a restart): offer this pod again.
            tracing::warn!("the farm forgot this pod; registering again");
            if let Err(e) = register(&node).await {
                tracing::warn!(error = %e, "registering again failed");
            }
            continue;
        }
        match phase {
            session::Phase::Serving(id) => {
                if !ending
                    && node.cfg.protocol == Protocol::Webdriver
                    && session::idle_for(&node).await > node.cfg.idle_timeout_secs * 1000
                {
                    tracing::info!(session = %id, "no command for too long; ending the session");
                    ending = true;
                    let n = node.clone();
                    tokio::spawn(async move {
                        session::end(&n, "ended after no command for too long").await
                    });
                }
                continue;
            }
            session::Phase::Finished => continue,
            session::Phase::Idle => {}
        }
        if beat.state.as_deref() != Some("leased") {
            continue;
        }
        let since = *claimed_at.get_or_insert_with(now_ms);
        if now_ms() - since > node.cfg.claim_timeout_secs * 1000 {
            let id = beat.session.unwrap_or_default();
            tracing::warn!(session = %id, "claimed but no session started; giving up");
            if session::begin(&node, &id, false).await.is_ok() {
                session::finish(&node, Some(session::NEVER_CONNECTED.into())).await;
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
            let _ = node.farm.retire().await;
            tracing::info!("stopped while idle");
            node.exit.cancel();
        }
        session::Phase::Serving(id) => {
            tracing::info!(session = %id, "stopping after the current session")
        }
        session::Phase::Finished => {}
    }
}
