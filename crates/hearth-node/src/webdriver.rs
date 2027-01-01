//! WebDriver sessions: chromedriver or geckodriver on localhost, with the node in front.
//!
//! The client only ever sees the farm's session id; the node maps it to the driver's own id.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use hearth_core::model::{Engine, Video};
use hearth_core::w3c::{
    error_body, merged_capabilities, new_session_body, strip_farm_capabilities,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use crate::process::wait_for_port;
use crate::{Cli, Node, forbidden, session};

const MAX_BODY: usize = 64 * 1024 * 1024;
/// How long a driver may take to start a browser. Drivers give up by themselves well before.
const START: Duration = Duration::from_secs(180);
/// How long a driver may take to close its browser before the node goes on without it.
const CLOSE: Duration = Duration::from_secs(10);

/// Starts the engine's WebDriver on localhost.
pub async fn start_driver(cfg: &Cli) -> Result<Child> {
    let port = cfg.backend_port.to_string();
    let mut cmd = match cfg.engine {
        Engine::Chromium => {
            let mut c = Command::new("chromedriver");
            c.arg(format!("--port={port}"))
                .arg("--allowed-ips=127.0.0.1");
            c
        }
        Engine::Firefox => {
            let mut c = Command::new("geckodriver");
            c.args(["--host", "127.0.0.1", "--port", &port]);
            c
        }
        Engine::Webkit => anyhow::bail!("WebDriver pools support chromium and firefox"),
    };
    let log_path = cfg.work_dir.join("driver.log");
    let log = std::fs::File::create(&log_path)?;
    let mut child = cmd
        .env("DISPLAY", &cfg.display.display)
        .stdout(log.try_clone()?)
        .stderr(log)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("cannot start the WebDriver")?;
    wait_for_port(&mut child, cfg.backend_port, "the WebDriver", &log_path).await?;
    Ok(child)
}

/// Adds what the farm needs to the client's capabilities: the browser binary, a window that fills
/// the recorded screen, and no sandbox (the pod is the sandbox). Returns the caps and whether the
/// browser is headed.
pub fn prepare_capabilities(
    mut caps: Map<String, Value>,
    engine: Engine,
    w: u32,
    h: u32,
) -> (Map<String, Value>, bool) {
    strip_farm_capabilities(&mut caps);
    let (key, binary) = match engine {
        Engine::Chromium => ("goog:chromeOptions", "/usr/bin/chromium"),
        _ => ("moz:firefoxOptions", "/usr/bin/firefox-esr"),
    };
    let opts = caps.entry(key).or_insert_with(|| json!({}));
    if !opts.is_object() {
        *opts = json!({});
    }
    let opts = opts.as_object_mut().expect("just made an object");
    // The farm's browser, always: a client-chosen binary would run any program in the pod.
    opts.insert("binary".into(), json!(binary));
    opts.retain(|k, _| {
        matches!(
            k.as_str(),
            "binary"
                | "args"
                | "prefs"
                | "excludeSwitches"
                | "mobileEmulation"
                | "perfLoggingPrefs"
                | "windowTypes"
                | "log"
                | "profile"
        )
    });
    let mut args: Vec<Value> = opts
        .get("args")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    args.retain(|a| a.as_str().is_some_and(crate::launch::safe_arg));
    let headless = args
        .iter()
        .filter_map(Value::as_str)
        .any(|a| a.starts_with("--headless") || a == "-headless");
    match engine {
        Engine::Chromium => {
            args.retain(|a| !a.as_str().unwrap_or_default().starts_with("--window-"));
            args.extend([
                json!("--no-sandbox"),
                json!(format!("--window-size={w},{h}")),
                json!("--window-position=0,0"),
            ]);
        }
        _ => args.extend([
            json!("-width"),
            json!(w.to_string()),
            json!("-height"),
            json!(h.to_string()),
        ]),
    }
    opts.insert("args".into(), Value::Array(args));
    caps.insert(
        "browserName".into(),
        json!(if engine == Engine::Chromium {
            "chrome"
        } else {
            "firefox"
        }),
    );
    caps.remove("browserVersion");
    caps.remove("platformName");
    (caps, !headless)
}

fn driver_url(node: &Node, path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", node.cfg.backend_port)
}

fn w3c_error(status: StatusCode, error: &str, message: &str) -> Response {
    (status, axum::Json(error_body(error, message))).into_response()
}

/// The gateway's settings for a new session.
#[derive(Deserialize)]
pub struct NewSessionQuery {
    /// Absent from a gateway that wants a recording.
    video: Option<Video>,
}

/// `POST /wd/new/{id}`: the gateway's new-session request for a claimed pod.
pub async fn new_session(
    State(node): State<Arc<Node>>,
    Path(id): Path<String>,
    Query(q): Query<NewSessionQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !node.authorized(&headers) {
        return forbidden();
    }
    session::outlive_client(|gone| async move {
        if let Err(e) = session::begin(&node, &id, true).await {
            return w3c_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "session not created",
                &e.to_string(),
            );
        }
        match start(&node, &id, q.video, &body, &gone).await {
            Ok(resp) => resp,
            Err(e) => {
                let msg = format!("{e:#}");
                tracing::warn!(session = %id, error = %msg, "webdriver session did not start");
                let answer = w3c_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "session not created",
                    &msg,
                );
                tokio::spawn(async move { session::end(&node, &msg).await });
                answer
            }
        }
    })
    .await
}

async fn start(
    node: &Arc<Node>,
    id: &str,
    video: Option<Video>,
    body: &[u8],
    gone: &CancellationToken,
) -> Result<Response> {
    let request: Value =
        serde_json::from_slice(body).context("the new-session body is not JSON")?;
    let (caps, headed) = prepare_capabilities(
        merged_capabilities(&request),
        node.cfg.engine,
        node.cfg.display.width,
        node.cfg.display.height,
    );
    let recording = session::record(node, headed, video).await?;
    let resp = reqwest::Client::new()
        .post(driver_url(node, "/session"))
        .json(&new_session_body(caps))
        .timeout(START)
        .send()
        .await
        .context("the WebDriver did not answer")?;
    let status = resp.status();
    let mut value: Value = resp
        .json()
        .await
        .context("the WebDriver answered with non-JSON")?;
    if !status.is_success() {
        let msg = value["value"]["message"]
            .as_str()
            .unwrap_or("the WebDriver refused the session")
            .to_string();
        anyhow::bail!(msg);
    }
    let driver_id = value["value"]["sessionId"]
        .as_str()
        .context("no sessionId from the WebDriver")?
        .to_string();
    if let Some(a) = node.active.lock().await.as_mut() {
        a.driver_session = Some(driver_id);
    }
    if gone.is_cancelled() {
        anyhow::bail!(session::NEVER_CONNECTED);
    }
    value["value"]["sessionId"] = json!(id);
    session::mark_running(node, id).await?;
    // WebDriver clients keep a session alive with commands; still, no session outlives the
    // pool's maximum duration.
    let (n, sid) = (node.clone(), id.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(n.cfg.max_session_secs)).await;
        if *n.phase.lock().await == session::Phase::Serving(sid.clone()) {
            tracing::info!(session = %sid, "max duration reached; ending the session");
            session::end(&n, session::MAX_DURATION).await;
        }
    });
    tracing::info!(session = %id, headed, recording, "webdriver session started");
    Ok((StatusCode::OK, axum::Json(value)).into_response())
}

/// `ANY /wd/session/{id}/...`: a command for the running session.
pub async fn command(
    State(node): State<Arc<Node>>,
    Path(params): Path<Vec<(String, String)>>,
    req: Request,
) -> Response {
    if !node.authorized(req.headers()) {
        return forbidden();
    }
    let id = params
        .iter()
        .find(|(k, _)| k == "id")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let rest = params
        .iter()
        .find(|(k, _)| k == "rest")
        .map(|(_, v)| v.clone());
    let driver = {
        let active = node.active.lock().await;
        active
            .as_ref()
            .filter(|a| a.id == id)
            .and_then(|a| a.driver_session.clone())
    };
    let Some(driver) = driver else {
        return w3c_error(
            StatusCode::NOT_FOUND,
            "invalid session id",
            "this session has ended",
        );
    };
    session::touch(&node).await;
    let method = req.method().clone();
    let ends = method == Method::DELETE && rest.is_none();
    let path = match &rest {
        Some(r) => format!("/session/{driver}/{r}"),
        None => format!("/session/{driver}"),
    };
    let body = match axum::body::to_bytes(req.into_body(), MAX_BODY).await {
        Ok(b) => b,
        Err(_) => {
            return w3c_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid argument",
                "request body too large",
            );
        }
    };
    if ends {
        return session::outlive_client(|_| async move { quit(&node, &path, body).await }).await;
    }
    forward(&node, method, &path, body).await
}

/// The client's own end of the session. A driver that does not close its browser in time is no
/// concern of the client: the pod, and everything in it, goes away.
async fn quit(node: &Arc<Node>, path: &str, body: Bytes) -> Response {
    session::settle(node, None).await;
    let closing = forward(node, Method::DELETE, path, body);
    let resp = match tokio::time::timeout(CLOSE, closing).await {
        Ok(resp) => resp,
        Err(_) => {
            tracing::warn!("the WebDriver did not close its session in time; going on without it");
            axum::Json(json!({"value": null})).into_response()
        }
    };
    let n = node.clone();
    tokio::spawn(async move { session::finish(&n, None).await });
    resp
}

async fn forward(node: &Node, method: Method, path: &str, body: Bytes) -> Response {
    let req = reqwest::Client::new()
        .request(method, driver_url(node, path))
        .header("content-type", "application/json; charset=utf-8")
        .body(body);
    match req.send().await {
        Ok(r) => {
            let status =
                StatusCode::from_u16(r.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let bytes = r.bytes().await.unwrap_or_default();
            (
                status,
                [("content-type", "application/json; charset=utf-8")],
                Body::from(bytes),
            )
                .into_response()
        }
        Err(e) => w3c_error(
            StatusCode::BAD_GATEWAY,
            "unknown error",
            &format!("the WebDriver did not answer: {e}"),
        ),
    }
}

/// Deletes the driver's session (so the browser closes cleanly) if there is one. Does not wait for
/// long: a driver that hangs must not keep the session open.
pub async fn end_driver_session(node: &Arc<Node>) {
    let driver = node
        .active
        .lock()
        .await
        .as_ref()
        .and_then(|a| a.driver_session.clone());
    if let Some(d) = driver {
        let closed = reqwest::Client::new()
            .delete(driver_url(node, &format!("/session/{d}")))
            .timeout(CLOSE)
            .send()
            .await;
        if let Err(e) = closed {
            tracing::warn!(error = %e, "the WebDriver did not close its session; going on without it");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn chromium_gets_binary_window_and_no_sandbox() {
        let (c, headed) = prepare_capabilities(
            caps(
                json!({"browserName": "chrome", "goog:chromeOptions": {"args": ["--lang=fr", "--window-size=1,1"]}, "hearth:options": {}}),
            ),
            Engine::Chromium,
            1280,
            800,
        );
        assert!(headed);
        assert!(c.get("hearth:options").is_none());
        let o = &c["goog:chromeOptions"];
        assert_eq!(o["binary"], "/usr/bin/chromium");
        assert_eq!(
            o["args"],
            json!([
                "--lang=fr",
                "--no-sandbox",
                "--window-size=1280,800",
                "--window-position=0,0"
            ])
        );
    }

    #[test]
    fn launcher_flags_are_dropped() {
        let (c, _) = prepare_capabilities(
            caps(
                json!({"goog:chromeOptions": {"args": ["--renderer-cmd-prefix=/bin/sh"], "extensions": ["x"], "binary": "/bin/sh"}}),
            ),
            Engine::Chromium,
            1,
            1,
        );
        let o = &c["goog:chromeOptions"];
        assert_eq!(o["binary"], "/usr/bin/chromium");
        assert!(o.get("extensions").is_none());
        assert!(
            !o["args"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a.as_str().unwrap().contains("cmd-prefix"))
        );
    }

    #[test]
    fn headless_is_respected_and_client_binary_replaced() {
        let (c, headed) = prepare_capabilities(
            caps(
                json!({"browserName": "firefox", "moz:firefoxOptions": {"args": ["-headless"], "binary": "/opt/ff"}}),
            ),
            Engine::Firefox,
            10,
            20,
        );
        assert!(!headed);
        assert_eq!(c["moz:firefoxOptions"]["binary"], "/usr/bin/firefox-esr");
        assert_eq!(c["browserName"], "firefox");
    }
}
