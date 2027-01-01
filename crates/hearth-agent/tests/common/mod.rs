//! A fake gateway and a fake device for the agent's integration tests.
// Each test binary uses part of this module.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, bail};
use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use hearth_agent::agent::{Agent, AgentOptions};
use hearth_agent::device::{Device, DeviceMeta, Frames};
use hearth_agent::gateway::Gateway;
use hearth_agent::model::{Heartbeat, Platform};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub const GATEWAY_TOKEN: &str = "agent-secret";
pub const APP: &[u8] = b"pretend this is an apk";

#[derive(Default)]
pub struct GatewayState {
    pub heartbeats: Mutex<Vec<Heartbeat>>,
    pub artifacts: Mutex<HashMap<String, Vec<u8>>>,
    pub downloads: AtomicU32,
    pub unauthorized: AtomicU32,
    /// Sessions the fake gateway tells the agent to give back in its heartbeat reply.
    pub release: Mutex<Vec<Value>>,
    /// Artifact names whose next uploads fail, and how often.
    pub failing_uploads: Mutex<HashMap<String, u32>>,
    /// Lost files the agent reported, by session.
    pub lost: Mutex<Vec<(String, Value)>>,
}

pub fn app_sha() -> String {
    hex::encode(Sha256::digest(APP))
}

fn authorized(state: &GatewayState, headers: &HeaderMap) -> bool {
    let ok = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == format!("Bearer {GATEWAY_TOKEN}"));
    if !ok {
        state.unauthorized.fetch_add(1, Ordering::SeqCst);
    }
    ok
}

/// Starts the fake gateway and returns its base URL.
pub async fn start_gateway(state: Arc<GatewayState>) -> String {
    let app = Router::new()
        .route("/internal/agent/heartbeat", post(heartbeat))
        .route("/internal/agent/apps/{sha}", get(app_download))
        .route(
            "/internal/agent/sessions/{session}/artifacts/{name}",
            put(artifact),
        )
        .route(
            "/internal/agent/sessions/{session}/artifact-error",
            post(artifact_error),
        )
        .with_state(state);
    serve(app).await
}

pub async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{addr}")
}

async fn heartbeat(
    State(s): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(hb): Json<Heartbeat>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !authorized(&s, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    s.heartbeats.lock().expect("lock").push(hb);
    let release = s.release.lock().expect("lock").clone();
    Json(json!({"ok": true, "release": release})).into_response()
}

async fn app_download(
    State(s): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Path(sha): Path<String>,
) -> Result<Vec<u8>, StatusCode> {
    if !authorized(&s, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    s.downloads.fetch_add(1, Ordering::SeqCst);
    if sha == app_sha() {
        Ok(APP.to_vec())
    } else if sha == "0".repeat(64) {
        // Serves the wrong bytes so the agent's checksum check must catch it.
        Ok(b"tampered".to_vec())
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

async fn artifact(
    State(s): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Path((session, name)): Path<(String, String)>,
    body: Bytes,
) -> StatusCode {
    if !authorized(&s, &headers) {
        return StatusCode::UNAUTHORIZED;
    }
    if let Some(left) = s.failing_uploads.lock().expect("lock").get_mut(&name)
        && *left > 0
    {
        *left -= 1;
        return StatusCode::INTERNAL_SERVER_ERROR;
    }
    s.artifacts
        .lock()
        .expect("lock")
        .insert(format!("{session}/{name}"), body.to_vec());
    StatusCode::CREATED
}

async fn artifact_error(
    State(s): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Path(session): Path<String>,
    Json(body): Json<Value>,
) -> StatusCode {
    if !authorized(&s, &headers) {
        return StatusCode::UNAUTHORIZED;
    }
    s.lost.lock().expect("lock").push((session, body));
    StatusCode::NO_CONTENT
}

/// A device that only records what was asked of it.
pub struct FakeDevice {
    pub id: String,
    pub pool: String,
    pub calls: Mutex<Vec<String>>,
    /// Resets fail while this is above zero.
    pub failing_resets: AtomicU32,
    /// The device's log cannot be read.
    pub no_log: AtomicBool,
    recording_dir: Mutex<Option<PathBuf>>,
}

impl FakeDevice {
    pub fn new(id: &str) -> Arc<Self> {
        Self::in_pool(id, "fake-pool")
    }

    pub fn in_pool(id: &str, pool: &str) -> Arc<Self> {
        Arc::new(Self {
            id: id.into(),
            pool: pool.into(),
            calls: Mutex::new(Vec::new()),
            failing_resets: AtomicU32::new(0),
            no_log: AtomicBool::new(false),
            recording_dir: Mutex::new(None),
        })
    }

    fn log(&self, call: impl Into<String>) {
        self.calls.lock().expect("lock").push(call.into());
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("lock").clone()
    }
}

#[async_trait]
impl Device for FakeDevice {
    fn id(&self) -> &str {
        &self.id
    }
    fn pool(&self) -> &str {
        &self.pool
    }
    fn platform(&self) -> Platform {
        Platform::Android
    }
    fn meta(&self) -> DeviceMeta {
        let caps = json!({"platformName": "Android", "appium:udid": "emulator-5554"});
        DeviceMeta {
            device_name: "Fake Phone".into(),
            os_version: "15".into(),
            appium_url: "http://127.0.0.1:4723".into(),
            caps: caps.as_object().cloned().unwrap_or_default(),
        }
    }
    async fn boot(&self) -> Result<()> {
        self.log("boot");
        Ok(())
    }
    async fn install_app(&self, app: &FsPath) -> Result<Map<String, Value>> {
        let bytes = tokio::fs::read(app).await?;
        if bytes != APP {
            bail!("installed the wrong bytes");
        }
        self.log(format!(
            "install {}",
            app.extension().and_then(|e| e.to_str()).unwrap_or("")
        ));
        let caps = json!({"appium:appPackage": "com.testzeus.hearth.demo"});
        Ok(caps.as_object().cloned().unwrap_or_default())
    }
    async fn start_recording(&self, dir: &FsPath) -> Result<()> {
        self.log("record");
        *self.recording_dir.lock().expect("lock") = Some(dir.to_path_buf());
        Ok(())
    }
    async fn stop_recording(&self) -> Result<Option<PathBuf>> {
        self.log("stop");
        let Some(dir) = self.recording_dir.lock().expect("lock").take() else {
            return Ok(None);
        };
        let path = dir.join("video.mp4");
        tokio::fs::write(&path, b"fake video").await?;
        Ok(Some(path))
    }
    async fn collect_log(&self, dir: &FsPath) -> Result<Option<PathBuf>> {
        if self.no_log.load(Ordering::SeqCst) {
            bail!("the device is offline");
        }
        let path = dir.join("device.log");
        tokio::fs::write(&path, b"fake log").await?;
        Ok(Some(path))
    }
    async fn reset(&self) -> Result<()> {
        self.log("reset");
        let left = self.failing_resets.load(Ordering::SeqCst);
        if left > 0 {
            self.failing_resets.store(left - 1, Ordering::SeqCst);
            bail!("reset broke");
        }
        Ok(())
    }
    async fn frames(&self) -> Result<Frames> {
        use futures::StreamExt;
        let frames = vec![
            Ok(Bytes::from_static(b"\xff\xd8jpeg1\xff\xd9")),
            Ok(Bytes::from_static(b"\xff\xd8jpeg2\xff\xd9")),
        ];
        Ok(futures::stream::iter(frames).boxed())
    }
    async fn shutdown(&self) {
        self.log("shutdown");
    }
}

pub struct Harness {
    pub gateway: Arc<GatewayState>,
    pub agent: Arc<Agent>,
    pub agent_url: String,
    pub device: Arc<FakeDevice>,
    pub http: reqwest::Client,
    pub work: tempfile::TempDir,
}

pub async fn harness() -> Harness {
    let gateway = Arc::new(GatewayState::default());
    let gw_url = start_gateway(gateway.clone()).await;
    let work = tempfile::tempdir().expect("tmp");
    let device = FakeDevice::new("host1-fake-pool-1");
    let opts = AgentOptions {
        host: "host1".into(),
        agent_url: "http://agent.test:4800".into(),
        work_dir: work.path().to_path_buf(),
        heartbeat: Duration::from_millis(100),
        app_cache_entries: 2,
        recover_every: Duration::from_millis(300),
    };
    let client = Gateway::new(&gw_url, GATEWAY_TOKEN).expect("gateway client");
    let agent = Agent::new(opts, client, vec![device.clone() as Arc<dyn Device>]);
    agent.start();
    let agent_url = serve(hearth_agent::server::router(agent.clone())).await;
    Harness {
        gateway,
        agent,
        agent_url,
        device,
        http: reqwest::Client::new(),
        work,
    }
}

impl Harness {
    /// Waits for a heartbeat whose first device is in `state`.
    pub async fn wait_state(&self, state: &str) -> Heartbeat {
        for _ in 0..200 {
            let last = self
                .gateway
                .heartbeats
                .lock()
                .expect("lock")
                .last()
                .cloned();
            if let Some(hb) = last {
                let v = serde_json::to_value(&hb).expect("json");
                if v["devices"][0]["state"] == state {
                    return hb;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("device never reported {state}");
    }

    /// Waits until any heartbeat so far showed the first device in `state`.
    pub async fn wait_seen(&self, state: &str) {
        for _ in 0..100 {
            let seen = self
                .gateway
                .heartbeats
                .lock()
                .expect("lock")
                .iter()
                .any(|hb| {
                    serde_json::to_value(hb).is_ok_and(|v| v["devices"][0]["state"] == state)
                });
            if seen {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("device never reported {state}");
    }

    pub async fn post(&self, path: &str, token: &str, body: Value) -> reqwest::Response {
        self.http
            .post(format!("{}{path}", self.agent_url))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .expect("request")
    }
}
