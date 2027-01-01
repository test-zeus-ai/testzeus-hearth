//! A node between a stub gateway and a stub browser or driver, for the fault tests.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, post, put};
use axum::{Json, Router};
use clap::Parser;
use hearth_node::farm::Farm;
use hearth_node::{Cli, NODE_TOKEN_HEADER, Node};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

pub const SESSION: &str = "s1";

/// What the stub gateway saw, and how it answers uploads.
#[derive(Default)]
pub struct Gateway {
    pub beats: Mutex<Vec<Instant>>,
    pub finished: Mutex<Vec<Value>>,
    pub stored: Mutex<Vec<String>>,
    pub uploads: Mutex<u32>,
    /// How often a session was called running.
    pub running: Mutex<u32>,
    /// Answers to the next uploads; once empty, uploads are stored.
    pub refusals: Mutex<VecDeque<(u16, Value)>>,
}

async fn serve(app: Router) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await });
    port
}

async fn start_gateway(gateway: Arc<Gateway>) -> u16 {
    async fn beat(State(g): State<Arc<Gateway>>) -> Json<Value> {
        g.beats.lock().unwrap().push(Instant::now());
        Json(json!({"known": true, "state": "leased", "session": SESSION}))
    }
    async fn finish(State(g): State<Arc<Gateway>>, Json(body): Json<Value>) -> StatusCode {
        g.finished.lock().unwrap().push(body);
        StatusCode::NO_CONTENT
    }
    async fn artifact(
        State(g): State<Arc<Gateway>>,
        Path((_, name)): Path<(String, String)>,
        body: Bytes,
    ) -> Response {
        *g.uploads.lock().unwrap() += 1;
        if let Some((status, body)) = g.refusals.lock().unwrap().pop_front() {
            return (StatusCode::from_u16(status).unwrap(), Json(body)).into_response();
        }
        let text = String::from_utf8_lossy(&body);
        g.stored.lock().unwrap().push(format!("{name}={text}"));
        StatusCode::CREATED.into_response()
    }
    async fn running(State(g): State<Arc<Gateway>>) -> StatusCode {
        *g.running.lock().unwrap() += 1;
        StatusCode::NO_CONTENT
    }
    let ok = || async { StatusCode::NO_CONTENT };
    serve(
        Router::new()
            .route("/internal/node/register", post(ok))
            .route("/internal/node/heartbeat", post(beat))
            .route("/internal/node/sessions/{id}/running", post(running))
            .route("/internal/node/sessions/{id}/finish", post(finish))
            .route(
                "/internal/node/sessions/{id}/artifacts/{name}",
                put(artifact),
            )
            .with_state(gateway),
    )
    .await
}

/// How long a driver takes to start a session, to end it (or answer `GET /hang`), and to answer
/// when it is asked to end it again.
#[derive(Clone, Copy, Default)]
pub struct Driver {
    pub start: Duration,
    pub end: Duration,
    pub end_again: Duration,
}

impl Driver {
    /// Starts a session and then never answers again.
    pub const HUNG: Self = Self {
        start: Duration::ZERO,
        end: Duration::MAX,
        end_again: Duration::MAX,
    };
}

pub async fn start_driver(driver: Driver) -> u16 {
    let asked = Arc::new(AtomicBool::new(false));
    let end = move || {
        let again = asked.swap(true, Ordering::Relaxed);
        let takes = if again { driver.end_again } else { driver.end };
        async move {
            tokio::time::sleep(takes).await;
            Json(json!({"value": null}))
        }
    };
    let new = move || async move {
        tokio::time::sleep(driver.start).await;
        Json(json!({"value": {"sessionId": "driver-1", "capabilities": {}}}))
    };
    serve(
        Router::new()
            .route("/session", post(new))
            .route("/session/{id}", delete(end.clone()))
            .route("/session/{id}/hang", axum::routing::get(end)),
    )
    .await
}

/// A browser's debugging port: accepts WebSocket handshakes and keeps each connection until the
/// browser `dies`.
pub async fn start_devtools(dies: Arc<tokio::sync::Notify>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let dies = dies.clone();
            tokio::spawn(async move {
                read_head(&mut tcp).await;
                let answer = "HTTP/1.1 101 Switching Protocols\r\nconnection: Upgrade\r\n\
                              upgrade: websocket\r\nsec-websocket-accept: x\r\n\r\n";
                tcp.write_all(answer.as_bytes()).await.unwrap();
                let mut buf = [0; 1024];
                loop {
                    tokio::select! {
                        () = dies.notified() => return,
                        n = tcp.read(&mut buf) => if n.unwrap_or(0) == 0 { return },
                    }
                }
            });
        }
    });
    port
}

async fn read_head(tcp: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        match tcp.read_u8().await {
            Ok(b) => head.push(b),
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&head).into_owned()
}

pub struct Farm1 {
    pub gateway: Arc<Gateway>,
    pub node: Arc<Node>,
    pub url: String,
    addr: String,
    pub served: JoinHandle<anyhow::Result<()>>,
    work: tempfile::TempDir,
}

/// Starts a node for `protocol`. `chromium` is the shell script that plays the browser.
pub async fn start(protocol: &str, backend: u16, chromium: &str, extra: &[&str]) -> Farm1 {
    let gateway = Arc::new(Gateway::default());
    let gateway_url = format!("http://127.0.0.1:{}", start_gateway(gateway.clone()).await);
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("chromium.sh"), chromium).unwrap();
    let stub = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/common/stub-chromium.sh");
    let (backend, dir) = (backend.to_string(), work.path().to_str().unwrap());
    let args = [
        "hearth-node",
        "--pod-name=p",
        "--pod-ip=127.0.0.1",
        "--pool=x",
        "--engine=chromium",
        "--protocol",
        protocol,
        "--gateway-url",
        &gateway_url,
        "--pod-token=t",
        "--backend-port",
        &backend,
        "--work-dir",
        dir,
        "--chromium-path",
        stub,
    ];
    let cfg = Cli::parse_from(args.iter().chain(extra));
    let node = Node::new(cfg, Farm::new(&gateway_url, "t").unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let served = tokio::spawn(hearth_node::serve(node.clone(), listener));
    Farm1 {
        gateway,
        node,
        url: format!("http://{addr}"),
        addr,
        served,
        work,
    }
}

impl Farm1 {
    pub fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        reqwest::Client::new()
            .request(method, format!("{}{path}", self.url))
            .header(NODE_TOKEN_HEADER, &self.node.token)
            .timeout(Duration::from_secs(20))
    }

    /// Starts the WebDriver session, as the gateway does.
    pub async fn new_webdriver_session(&self) {
        let (status, body) = self.ask_for_webdriver().await;
        assert_eq!(status, 200);
        assert_eq!(body["value"]["sessionId"], SESSION);
    }

    pub async fn ask_for_webdriver(&self) -> (u16, Value) {
        let caps = json!({"capabilities": {"alwaysMatch": {"goog:chromeOptions": {"args": ["--headless"]}}}});
        let resp = self
            .request(reqwest::Method::POST, &format!("/wd/new/{SESSION}"))
            .json(&caps)
            .send()
            .await
            .unwrap();
        (resp.status().as_u16(), resp.json().await.unwrap())
    }

    /// Connects a CDP client. Returns the connection and the head of the answer.
    pub async fn connect_cdp(&self) -> (TcpStream, String) {
        let mut tcp = self.ask_for_cdp().await;
        let head = read_head(&mut tcp).await;
        (tcp, head)
    }

    /// Sends the CDP handshake and leaves the answer unread.
    pub async fn ask_for_cdp(&self) -> TcpStream {
        let mut tcp = TcpStream::connect(&self.addr).await.unwrap();
        let ask = format!(
            "GET /session/{SESSION}?protocol=cdp&video=off HTTP/1.1\r\nhost: node\r\n\
             {NODE_TOKEN_HEADER}: {}\r\nconnection: Upgrade\r\nupgrade: websocket\r\n\
             sec-websocket-version: 13\r\nsec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
            self.node.token
        );
        tcp.write_all(ask.as_bytes()).await.unwrap();
        tcp
    }

    /// Puts a file where the session keeps its artifacts.
    pub fn leave_artifact(&self, name: &str, text: &str) {
        std::fs::write(self.out_dir().join(name), text).unwrap();
    }

    pub fn out_dir(&self) -> PathBuf {
        self.work.path().join(SESSION)
    }

    /// The finish call, which must come within `limit` and only once.
    pub async fn outcome(&self, limit: Duration) -> Value {
        let end = Instant::now() + limit;
        while self.gateway.finished.lock().unwrap().is_empty() {
            assert!(Instant::now() < end, "the session did not end in {limit:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let finished = self.gateway.finished.lock().unwrap().clone();
        assert_eq!(finished.len(), 1, "{finished:?}");
        finished[0].clone()
    }
}
