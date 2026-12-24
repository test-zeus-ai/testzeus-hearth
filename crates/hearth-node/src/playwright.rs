//! Playwright and CDP sessions: a WebSocket spliced from the gateway to Playwright's server, or
//! to a Chromium the node launches with remote debugging.

use std::path::{Path as FsPath, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use hearth_core::model::{Engine, Video};
use hearth_core::proxy::{Refused, header_value, pick_headers, splice_websocket};
use serde::Deserialize;
use tokio::process::{Child, Command};

use crate::{Cli, Node, forbidden, launch, session};

/// Starts `playwright run-server` on localhost and waits for it to accept connections.
pub async fn start_server(cfg: &Cli) -> Result<Child> {
    let log = std::fs::File::create(cfg.work_dir.join("playwright-server.log"))?;
    let child = Command::new("playwright")
        .args(["run-server", "--host", "127.0.0.1", "--port"])
        .arg(cfg.backend_port.to_string())
        .env("DISPLAY", &cfg.display.display)
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .context("cannot start `playwright run-server`; is Playwright installed in the image?")?;
    wait_for_port(cfg.backend_port, "Playwright's server").await?;
    Ok(child)
}

pub async fn wait_for_port(port: u16, what: &str) -> Result<()> {
    for _ in 0..300 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!("{what} did not start on port {port}")
}

#[derive(Deserialize)]
pub struct ConnectQuery {
    #[serde(default)]
    protocol: Option<String>,
    /// Absent from a gateway that wants a recording.
    video: Option<Video>,
}

/// `GET /session/{id}`: the gateway's WebSocket for a claimed session.
pub async fn connect(
    State(node): State<Arc<Node>>,
    Path(id): Path<String>,
    Query(q): Query<ConnectQuery>,
    req: Request,
) -> Response {
    if !node.authorized(req.headers()) {
        return forbidden();
    }
    let cdp = q.protocol.as_deref() == Some("cdp");
    if let Err(e) = session::begin(&node, &id, true).await {
        return (StatusCode::CONFLICT, e.to_string()).into_response();
    }
    match run(&node, &id, cdp, q.video, req).await {
        Ok(resp) => resp,
        Err(e) => {
            tracing::warn!(session = %id, error = %format!("{e:#}"), "session did not start");
            let status = e
                .downcast_ref::<Refused>()
                .map_or(StatusCode::BAD_GATEWAY, |r| r.status);
            let msg = format!("{e:#}");
            let n = node.clone();
            tokio::spawn(async move { session::finish(&n, Some(msg)).await });
            (status, e.to_string()).into_response()
        }
    }
}

async fn run(
    node: &Arc<Node>,
    id: &str,
    cdp: bool,
    video: Option<Video>,
    mut req: Request,
) -> Result<Response> {
    let headers = req.headers().clone();
    let (upstream, path, forward, headed) = if cdp {
        let (port, path) = launch_chromium(node).await?;
        (format!("127.0.0.1:{port}"), path, Default::default(), true)
    } else {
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
        (
            format!("127.0.0.1:{}", node.cfg.backend_port),
            "/".to_string(),
            forward,
            headed,
        )
    };
    let recording = session::record(node, headed, video).await?;
    let upgrade = hyper::upgrade::on(&mut req);
    let spliced = splice_websocket(upgrade, &headers, &upstream, &path, forward).await?;
    if let Some(a) = node.active.lock().await.as_mut() {
        a.abort = Some(spliced.abort.clone());
    }
    session::mark_running(node, id).await?;
    tracing::info!(session = %id, cdp, headed, recording, "session started");

    let (node2, id2) = (node.clone(), id.to_string());
    let done = spliced.done;
    tokio::spawn(async move {
        let limit = Duration::from_secs(node2.cfg.max_session_secs);
        let reason = tokio::select! {
            end = done => match end { Ok(e) if !e.error => "client closed", _ => "connection ended" },
            _ = tokio::time::sleep(limit) => "max duration reached",
        };
        tracing::info!(session = %id2, reason, "session ended");
        let error = (reason == "max duration reached").then(|| reason.to_string());
        session::finish(&node2, error).await;
    });
    Ok(spliced.response.map(Body::new))
}

/// Finds Playwright's Chromium in the image.
fn chromium_binary() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("HEARTH_CHROMIUM_PATH") {
        return Ok(PathBuf::from(p));
    }
    let root =
        std::env::var("PLAYWRIGHT_BROWSERS_PATH").unwrap_or_else(|_| "/ms-playwright".into());
    let mut dirs: Vec<_> = std::fs::read_dir(&root)
        .with_context(|| format!("cannot read {root}"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("chromium-"))
        })
        .collect();
    dirs.sort();
    for dir in dirs.iter().rev() {
        for sub in [
            "chrome-linux/chrome",
            "chrome-linux64/chrome",
            "chrome-linux-arm64/chrome",
        ] {
            let candidate = dir.join(sub);
            if candidate.exists() {
                return Ok(candidate);
            }
        }
    }
    bail!("no Chromium found under {root}")
}

/// Launches a headed Chromium with remote debugging and returns its port and browser path.
async fn launch_chromium(node: &Arc<Node>) -> Result<(u16, String)> {
    if node.cfg.engine != Engine::Chromium {
        bail!("CDP is only available on Chromium pools");
    }
    let dir = {
        let active = node.active.lock().await;
        active
            .as_ref()
            .map(|a| a.out_dir.clone())
            .context("no active session")?
    };
    let profile = dir.join("profile");
    let (w, h) = (node.cfg.display.width, node.cfg.display.height);
    let child = Command::new(chromium_binary()?)
        .args([
            "--remote-debugging-port=0",
            "--no-first-run",
            "--no-default-browser-check",
        ])
        .args([
            "--no-sandbox",
            "--disable-dev-shm-usage",
            "--window-position=0,0",
        ])
        .arg(format!("--window-size={w},{h}"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("about:blank")
        .env("DISPLAY", &node.cfg.display.display)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("cannot start Chromium")?;
    if let Some(a) = node.active.lock().await.as_mut() {
        a.browser = Some(child);
    }
    let found = read_devtools_port(&profile).await?;
    // The profile is not an artifact.
    Ok(found)
}

/// Chromium writes `DevToolsActivePort`: the port, then the browser WebSocket path.
async fn read_devtools_port(profile: &FsPath) -> Result<(u16, String)> {
    let file = profile.join("DevToolsActivePort");
    for _ in 0..200 {
        if let Ok(text) = tokio::fs::read_to_string(&file).await
            && let Some(found) = parse_devtools_port(&text)
        {
            return Ok(found);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!("Chromium did not open its debugging port")
}

fn parse_devtools_port(text: &str) -> Option<(u16, String)> {
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    path.starts_with("/devtools/")
        .then(|| (port, path.to_string()))
}

#[cfg(test)]
mod tests {
    use super::parse_devtools_port;

    #[test]
    fn parses_devtools_active_port() {
        assert_eq!(
            parse_devtools_port("39231\n/devtools/browser/abc-123\n"),
            Some((39231, "/devtools/browser/abc-123".into()))
        );
        assert_eq!(parse_devtools_port("39231\n"), None);
        assert_eq!(parse_devtools_port("x\n/devtools/browser/a"), None);
    }
}
