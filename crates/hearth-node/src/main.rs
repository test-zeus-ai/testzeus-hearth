//! hearth-node: runs inside one browser pod and serves exactly one session.
//!
//! On start it brings up a virtual screen and Playwright's browser server, then registers the pod
//! as ready in Redis. The gateway claims the pod and opens `/session/<id>`; the node records the
//! screen while the client works, uploads the artifacts when the client leaves, and exits. The
//! operator replaces the pod with a fresh one, so nothing carries over between sessions.

mod artifacts;
mod display;
mod launch;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use clap::Parser;
use hearth_core::auth::{constant_time_eq, random_token};
use hearth_core::model::{Engine, SessionState};
use hearth_core::proxy::{Refused, header_value, pick_headers, splice_websocket};
use hearth_core::store::{PodInfo, Store, now_ms};
use hearth_core::telemetry;
use object_store::ObjectStore;
use serde::Deserialize;
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, Notify};

#[derive(Debug, Parser)]
#[command(name = "hearth-node", version)]
struct Cli {
    #[arg(long, env = "HEARTH_POD_NAME")]
    pod_name: String,
    #[arg(long, env = "HEARTH_POD_IP")]
    pod_ip: String,
    #[arg(long, env = "HEARTH_POOL")]
    pool: String,
    #[arg(long, env = "HEARTH_ENGINE")]
    engine: Engine,
    #[arg(long, env = "HEARTH_REDIS_URL")]
    redis_url: String,
    #[arg(long, env = "HEARTH_REDIS_PREFIX", default_value = "hearth")]
    redis_prefix: String,
    #[arg(long, env = "HEARTH_NODE_PORT", default_value_t = 3000)]
    port: u16,
    /// Local port of Playwright's browser server.
    #[arg(long, env = "HEARTH_PLAYWRIGHT_PORT", default_value_t = 3001)]
    playwright_port: u16,
    /// Longest a session may run before the node ends it.
    #[arg(long, env = "HEARTH_MAX_SESSION_SECS", default_value_t = 3600)]
    max_session_secs: u64,
    /// A claim that is not followed by a connection within this time is dropped.
    #[arg(long, env = "HEARTH_CLAIM_TIMEOUT_SECS", default_value_t = 60)]
    claim_timeout_secs: u64,
    #[arg(long, env = "HEARTH_WORK_DIR", default_value = "/tmp/hearth")]
    work_dir: PathBuf,
    #[command(flatten)]
    display: display::DisplayConfig,
    #[command(flatten)]
    storage: hearth_core::storage::StorageConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Idle,
    Serving(String),
    Finished,
}

struct Node {
    cfg: Cli,
    store: Store,
    objects: Option<Arc<dyn ObjectStore>>,
    token: String,
    phase: Mutex<Phase>,
    exit: Notify,
}

#[tokio::main]
async fn main() -> Result<()> {
    telemetry::init("hearth-node");
    let cfg = Cli::parse();
    tokio::fs::create_dir_all(&cfg.work_dir).await?;
    let store = Store::connect(&cfg.redis_url, &cfg.redis_prefix).await?;
    let objects = hearth_core::storage::open(&cfg.storage)?;

    let _xvfb = display::start_xvfb(&cfg.display).await?;
    let _server = start_playwright_server(&cfg).await?;

    let node = Arc::new(Node {
        token: random_token(24),
        cfg,
        store,
        objects,
        phase: Mutex::new(Phase::Idle),
        exit: Notify::new(),
    });
    let app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/session/{id}", get(session))
        .with_state(node.clone());
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", node.cfg.port)).await?;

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
        .await?;
    tracing::info!(pod = %node.cfg.pod_name, pool = %node.cfg.pool, "ready for a session");
    tokio::spawn(heartbeat(node.clone()));
    tokio::spawn(on_sigterm(node.clone()));

    let shutdown = node.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move { shutdown.exit.notified().await })
        .await?;
    tracing::info!("node done");
    Ok(())
}

/// Starts `playwright run-server` on localhost and waits for it to accept connections.
async fn start_playwright_server(cfg: &Cli) -> Result<Child> {
    let log = std::fs::File::create(cfg.work_dir.join("playwright-server.log"))?;
    let child = Command::new("playwright")
        .args(["run-server", "--host", "127.0.0.1", "--port"])
        .arg(cfg.playwright_port.to_string())
        .env("DISPLAY", &cfg.display.display)
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .context("cannot start `playwright run-server`; is Playwright installed in the image?")?;
    for _ in 0..300 {
        if tokio::net::TcpStream::connect(("127.0.0.1", cfg.playwright_port))
            .await
            .is_ok()
        {
            return Ok(child);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!(
        "Playwright's server did not start on port {}",
        cfg.playwright_port
    )
}

#[derive(Deserialize)]
struct SessionQuery {
    token: String,
}

/// The gateway's connection for a claimed session.
async fn session(
    State(node): State<Arc<Node>>,
    Path(id): Path<String>,
    Query(q): Query<SessionQuery>,
    req: Request,
) -> Response {
    if !constant_time_eq(&q.token, &node.token) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match start_session(&node, &id, req).await {
        Ok(resp) => resp,
        Err(e) => {
            tracing::warn!(session = %id, error = %e, "session did not start");
            let status = e
                .downcast_ref::<Refused>()
                .map_or(StatusCode::BAD_GATEWAY, |r| r.status);
            (status, e.to_string()).into_response()
        }
    }
}

async fn start_session(node: &Arc<Node>, id: &str, req: Request) -> Result<Response> {
    let claimed = node.store.pod(&node.cfg.pod_name).await?;
    if claimed.and_then(|p| p.session).as_deref() != Some(id) {
        bail!("this pod was not claimed for session {id}");
    }
    {
        let mut phase = node.phase.lock().await;
        if *phase != Phase::Idle {
            bail!("this pod already served a session");
        }
        *phase = Phase::Serving(id.to_string());
    }
    let out_dir = node.cfg.work_dir.join(id);
    match run_session(node, id, req, out_dir.clone()).await {
        Ok(resp) => Ok(resp),
        Err(e) => {
            // The pod is spent either way: record the failure and let the operator replace it.
            let (node, id, msg) = (node.clone(), id.to_string(), format!("{e:#}"));
            tokio::spawn(async move { finish(&node, &id, None, out_dir, Some(msg)).await });
            Err(e)
        }
    }
}

async fn run_session(
    node: &Arc<Node>,
    id: &str,
    mut req: Request,
    out_dir: PathBuf,
) -> Result<Response> {
    tokio::fs::create_dir_all(&out_dir).await?;
    let headers = req.headers().clone();
    let (launch, headed) = launch::merge(
        headers
            .get("x-playwright-launch-options")
            .and_then(|v| v.to_str().ok()),
        node.cfg.engine,
        node.cfg.display.width,
        node.cfg.display.height,
    );
    let mut forward = pick_headers(&headers, &["user-agent", "x-playwright-*"]);
    forward.insert("x-playwright-launch-options", header_value(&launch)?);
    let recorder = headed
        .then(|| display::Recorder::start(&node.cfg.display, &out_dir))
        .transpose()?;

    let upgrade = hyper::upgrade::on(&mut req);
    let upstream = format!("127.0.0.1:{}", node.cfg.playwright_port);
    let spliced = splice_websocket(upgrade, &headers, &upstream, "/", forward).await?;
    node.store
        .update_session(
            id,
            &[
                ("state", SessionState::Running.as_str().into()),
                ("startedMs", now_ms().to_string()),
            ],
        )
        .await?;
    tracing::info!(session = %id, headed, "session started");

    let (node2, id2) = (node.clone(), id.to_string());
    tokio::spawn(async move {
        let limit = Duration::from_secs(node2.cfg.max_session_secs);
        let reason = tokio::select! {
            end = spliced.done => if end.map(|e| e.error).unwrap_or(true) { "connection error" } else { "client closed" },
            _ = tokio::time::sleep(limit) => { spliced.abort.abort(); "max duration reached" },
        };
        tracing::info!(session = %id2, reason, "session ended");
        finish(&node2, &id2, recorder, out_dir, None).await;
    });
    Ok(spliced.response.map(Body::new))
}

/// Stops recording, uploads artifacts, records the outcome and tells the node to exit.
async fn finish(
    node: &Arc<Node>,
    id: &str,
    recorder: Option<display::Recorder>,
    out_dir: PathBuf,
    error: Option<String>,
) {
    *node.phase.lock().await = Phase::Finished;
    let _ = node
        .store
        .set_session_state(id, SessionState::Finishing)
        .await;
    if let Some(r) = recorder {
        r.stop().await;
    }
    let mut fields = vec![("endedMs", now_ms().to_string())];
    match upload(node, id, &out_dir).await {
        Ok(Some((prefix, names))) => {
            fields.push(("artifactPrefix", prefix));
            fields.push((
                "artifacts",
                serde_json::to_string(&names).unwrap_or_default(),
            ));
        }
        Ok(None) => {}
        Err(e) => tracing::error!(session = %id, error = %e, "artifact upload failed"),
    }
    let state = if error.is_some() {
        SessionState::Failed
    } else {
        SessionState::Done
    };
    fields.push(("state", state.as_str().into()));
    if let Some(e) = error {
        fields.push(("error", e));
    }
    if let Err(e) = node.store.update_session(id, &fields).await {
        tracing::error!(session = %id, error = %e, "cannot record the session outcome");
    }
    if let Some(s) = node.store.session(id).await.ok().flatten() {
        let _ = node.store.release_team_slot(&s.team).await;
    }
    let _ = node
        .store
        .finish_pod(&node.cfg.pool, &node.cfg.pod_name)
        .await;
    node.exit.notify_one();
}

async fn upload(
    node: &Node,
    id: &str,
    dir: &std::path::Path,
) -> Result<Option<(String, Vec<String>)>> {
    let Some(objects) = &node.objects else {
        return Ok(None);
    };
    let Some(s) = node.store.session(id).await? else {
        return Ok(None);
    };
    let prefix = artifacts::prefix(&s.team, id, s.created_ms);
    let names = artifacts::upload_dir(objects, dir, &prefix).await?;
    Ok(Some((prefix, names)))
}

/// Keeps the pod's registration fresh, and gives up a claim nobody connected to.
async fn heartbeat(node: Arc<Node>) {
    let mut claimed_at: Option<u64> = None;
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if let Err(e) = node.store.heartbeat_pod(&node.cfg.pod_name).await {
            tracing::warn!(error = %e, "heartbeat failed");
            continue;
        }
        if *node.phase.lock().await != Phase::Idle {
            continue;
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
            tracing::warn!(session = %id, "claimed but nobody connected; giving up");
            let dir = node.cfg.work_dir.join(&id);
            finish(
                &node,
                &id,
                None,
                dir,
                Some("the client never connected".into()),
            )
            .await;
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
        Phase::Idle => {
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
        Phase::Serving(id) => tracing::info!(session = %id, "stopping after the current session"),
        Phase::Finished => {}
    }
}
