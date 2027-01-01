//! hearth-gateway: the one URL runners and people use. Stateless; every replica serves every
//! session because all shared state is in Redis.

mod allocate;
mod api;
mod apps;
mod auth;
mod devices;
mod error;
mod hosts;
mod live;
mod metrics;
mod node_api;
mod playwright;
mod usage;
mod webdriver;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::http::{HeaderValue, header};
use axum::response::IntoResponse;
use axum::routing::{any, get, post, put};
use axum::serve::{Listener, ListenerExt};
use clap::Parser;
use hearth_core::storage::{StorageConfig, open};
use hearth_core::store::Store;
use hearth_core::telemetry;
use object_store::ObjectStore;
use tokio_util::task::TaskTracker;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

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
    /// The built web UI; served at `/` when the folder exists.
    #[arg(long, env = "HEARTH_UI_DIR", default_value = "/usr/share/hearth/ui")]
    ui_dir: PathBuf,
    #[command(flatten)]
    storage: StorageConfig,
}

#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub objects: Option<Arc<dyn ObjectStore>>,
    pub metrics: metrics::Metrics,
    /// For calls to browser pods, agents and Appium servers.
    pub http: reqwest::Client,
    /// The WebSockets this gateway carries. The HTTP server forgets a connection once it is a
    /// WebSocket, so whoever opens one adds it here, before answering the request.
    pub open: TaskTracker,
}

#[tokio::main]
async fn main() -> Result<()> {
    telemetry::init("hearth-gateway");
    let cli = Cli::parse();
    let state = AppState {
        store: Store::connect(&cli.redis_url, &cli.redis_prefix).await?,
        objects: open(&cli.storage)?,
        metrics: metrics::Metrics::new(),
        http: reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .pool_idle_timeout(Duration::from_secs(60))
            .build()?,
        open: TaskTracker::new(),
    };
    let open = state.open.clone();
    tokio::spawn(devices::reaper(state.clone()));
    tokio::spawn(usage::snapshots(state.clone()));
    let app = router(state, &cli.ui_dir);
    let listener = tokio::net::TcpListener::bind(&cli.listen).await?;
    tracing::info!(listen = %cli.listen, "gateway listening");
    // Commands and events are small messages; without this Nagle's algorithm can hold one back
    // until the peer acknowledges the previous one.
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    let stop = shutdown_signal(Duration::from_secs(cli.drain_secs));
    serve(listener, app, open, stop).await?;
    telemetry::shutdown();
    Ok(())
}

/// Serves until `stop`, then takes no new connections and returns once the requests under way and
/// the `open` WebSockets have ended.
async fn serve<L>(
    listener: L,
    app: Router,
    open: TaskTracker,
    stop: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()>
where
    L: Listener,
    L::Addr: std::fmt::Debug,
{
    axum::serve(listener, app)
        .with_graceful_shutdown(stop)
        .await?;
    open.close();
    if !open.is_empty() {
        tracing::info!(open = open.len(), "waiting for open sessions");
    }
    open.wait().await;
    Ok(())
}

/// `GET /join.sh`: the script the "Add a Mac" command pipes to `sh`. It holds no secrets; the
/// join code is an argument.
async fn join_script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/x-shellscript; charset=utf-8")],
        include_str!("join.sh"),
    )
}

fn wd_routes() -> Router<AppState> {
    Router::new()
        .route("/status", get(webdriver::status))
        .route("/session", post(webdriver::new_session))
        .route("/session/{id}", any(webdriver::command))
        .route("/session/{id}/{*rest}", any(webdriver::command))
}

fn router(state: AppState, ui_dir: &std::path::Path) -> Router {
    let api = Router::new()
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/me", get(api::me))
        .route("/pools", get(api::pools))
        .route("/pools/{name}/prepare", post(api::prepare))
        .route("/sessions", get(api::sessions))
        .route("/sessions/{id}", get(api::session).delete(live::stop))
        .route("/sessions/{id}/live", get(live::live))
        .route("/sessions/{id}/control", get(live::control))
        .route("/sessions/{id}/artifacts/{name}", get(api::artifact))
        .route("/hosts", get(hosts::list).post(hosts::create))
        .route("/hosts/{name}", get(hosts::get_one).delete(hosts::remove))
        .route("/hosts/{name}/plan", put(hosts::set_plan))
        .route("/hosts/{name}/drain", post(hosts::drain))
        .route("/hosts/{name}/resume", post(hosts::resume))
        .route("/hosts/{name}/join-code", post(hosts::join_code))
        .route(
            "/apps",
            get(apps::list)
                .post(apps::upload)
                .layer(DefaultBodyLimit::disable()),
        );
    let agent = Router::new()
        .route("/heartbeat", post(devices::agent_api::heartbeat))
        .route("/join", post(hosts::join))
        .route("/apps/{sha}", get(devices::agent_api::download_app))
        .route(
            "/sessions/{session}/artifacts/{name}",
            put(devices::agent_api::upload_artifact).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/sessions/{session}/artifact-error",
            post(devices::agent_api::artifact_error),
        );
    let node = Router::new()
        .route("/register", post(node_api::register))
        .route("/heartbeat", post(node_api::heartbeat))
        .route("/retire", post(node_api::retire))
        .route("/sessions/{id}/running", post(node_api::running))
        .route("/sessions/{id}/finish", post(node_api::finish))
        .route(
            "/sessions/{id}/artifacts/{name}",
            put(node_api::artifact).layer(DefaultBodyLimit::disable()),
        );
    let mut app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(ready))
        .route("/metrics", get(metrics_text))
        .route("/join.sh", get(join_script))
        .route("/playwright/{engine}", get(playwright::connect))
        .route("/cdp/{engine}", get(playwright::connect_cdp))
        .nest("/api", api)
        .nest("/internal/agent", agent)
        .nest("/internal/node", node)
        .nest("/wd/hub", wd_routes())
        .merge(wd_routes());
    if ui_dir.join("index.html").exists() {
        // The UI build writes `.br` and `.gz` next to each text file; files without one are sent
        // as they are.
        let index = ServeFile::new(ui_dir.join("index.html"))
            .precompressed_br()
            .precompressed_gzip();
        // Asset names are content-hashed; still, always revalidate so an upgrade shows at once.
        let ui = tower::ServiceBuilder::new()
            .layer(SetResponseHeaderLayer::if_not_present(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache"),
            ))
            .layer(SetResponseHeaderLayer::overriding(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(
                    "default-src 'self'; img-src 'self' data: blob:; media-src 'self'; \
                     connect-src 'self'; style-src 'self'; font-src 'self'; frame-ancestors 'none'; \
                     base-uri 'self'; form-action 'self'",
                ),
            ))
            .layer(SetResponseHeaderLayer::overriding(
                header::X_FRAME_OPTIONS,
                HeaderValue::from_static("DENY"),
            ))
            .layer(SetResponseHeaderLayer::overriding(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ))
            .layer(SetResponseHeaderLayer::overriding(
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            ))
            .service(
                ServeDir::new(ui_dir)
                    .precompressed_br()
                    .precompressed_gzip()
                    .fallback(index),
            );
        app = app.fallback_service(ui);
    }
    app.layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(axum::middleware::from_fn(usage::record_host))
        .with_state(state)
}

async fn metrics_text(State(s): State<AppState>) -> impl IntoResponse {
    let body = format!(
        "{}{}",
        metrics::pool_gauges(&s.store).await,
        s.metrics.encode()
    );
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], body)
}

async fn ready(State(s): State<AppState>) -> impl IntoResponse {
    match s.store.ping().await {
        Ok(()) => (StatusCode::OK, "ready"),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "redis unreachable"),
    }
}

/// Resolves on SIGTERM. Whatever is still open `drain` later is cut: the process exits.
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

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::extract::Request;
    use hearth_core::proxy::splice_websocket;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    use super::*;

    /// Reads one HTTP head, up to the empty line.
    async fn read_head(s: &mut TcpStream) -> String {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(s.read_u8().await.unwrap());
        }
        String::from_utf8(head).unwrap()
    }

    /// A browser pod that takes one WebSocket and sends back every byte.
    async fn echo_pod() -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            read_head(&mut s).await;
            s.write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nconnection: upgrade\r\n\
                  upgrade: websocket\r\nsec-websocket-accept: x\r\n\r\n",
            )
            .await
            .unwrap();
            let (mut r, mut w) = s.split();
            let _ = tokio::io::copy(&mut r, &mut w).await;
        });
        addr
    }

    #[tokio::test]
    async fn a_stopping_gateway_waits_for_open_sessions() {
        let pod = echo_pod().await;
        let open = TaskTracker::new();
        let sessions = open.clone();
        let app = Router::new().route(
            "/",
            get(async move |mut req: Request| {
                let headers = req.headers().clone();
                let client = hyper::upgrade::on(&mut req);
                let spliced = splice_websocket(client, &headers, &pod, "/", Default::default())
                    .await
                    .unwrap();
                sessions.spawn(spliced.done);
                spliced.response.map(Body::new)
            }),
        );
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let mut gateway = tokio::spawn(serve(l, app, open, async {
            let _ = stopped.await;
        }));

        let mut client = TcpStream::connect(addr).await.unwrap();
        client
            .write_all(
                b"GET / HTTP/1.1\r\nhost: x\r\nconnection: upgrade\r\nupgrade: websocket\r\n\
                  sec-websocket-version: 13\r\nsec-websocket-key: x\r\n\r\n",
            )
            .await
            .unwrap();
        assert!(read_head(&mut client).await.starts_with("HTTP/1.1 101"));

        stop.send(()).unwrap();
        let early = timeout(Duration::from_millis(300), &mut gateway).await;
        assert!(early.is_err(), "the gateway left an open session behind");
        assert!(TcpStream::connect(addr).await.is_err(), "takes no new ones");
        let mut back = [0; 4];
        client.write_all(b"ping").await.unwrap();
        client.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"ping");

        // The last session is over: nothing to wait for any more.
        drop(client);
        let end = timeout(Duration::from_secs(5), gateway).await;
        end.expect("the gateway did not stop").unwrap().unwrap();
    }
}
