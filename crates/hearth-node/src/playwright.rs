//! Playwright and CDP sessions: a WebSocket spliced from the gateway to Playwright's server, or
//! to a Chromium the node launches with remote debugging.

use std::path::{Path as FsPath, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use hearth_core::model::{Engine, Video};
use hearth_core::proxy::{Refused, SpliceEnd, header_value, pick_headers, splice_websocket};
use serde::Deserialize;
use tokio::process::{Child, Command};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::process::{Browser, Ended, Output, wait_for_port};
use crate::{Cli, Node, forbidden, launch, session};

/// A browser that died closes its connection first, and shows as ended a moment later.
const EXIT_SHOWS: Duration = Duration::from_millis(300);
/// How long the client has to read what a browser sent before it ended.
const LAST_WORDS: Duration = Duration::from_secs(5);
const NOT_STARTED: &str = "Chromium did not start";

/// Starts `playwright run-server` on localhost and waits for it to accept connections.
pub async fn start_server(cfg: &Cli) -> Result<Child> {
    let log_path = cfg.work_dir.join("playwright-server.log");
    let log = std::fs::File::create(&log_path)?;
    let mut child = Command::new("playwright")
        .args(["run-server", "--host", "127.0.0.1", "--port"])
        .arg(cfg.backend_port.to_string())
        .env("DISPLAY", &cfg.display.display)
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .context("cannot start `playwright run-server`; is Playwright installed in the image?")?;
    wait_for_port(
        &mut child,
        cfg.backend_port,
        "Playwright's server",
        &log_path,
    )
    .await?;
    Ok(child)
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
    session::outlive_client(|gone| async move {
        if let Err(e) = session::begin(&node, &id, true).await {
            return (StatusCode::CONFLICT, e.to_string()).into_response();
        }
        match run(&node, &id, cdp, q.video, req, &gone).await {
            Ok(resp) => resp,
            Err(e) => {
                tracing::warn!(session = %id, error = %format!("{e:#}"), "session did not start");
                let status = e
                    .downcast_ref::<Refused>()
                    .map_or(StatusCode::BAD_GATEWAY, |r| r.status);
                let msg = format!("{e:#}");
                tokio::spawn(async move { session::finish(&node, Some(msg)).await });
                (status, e.to_string()).into_response()
            }
        }
    })
    .await
}

async fn run(
    node: &Arc<Node>,
    id: &str,
    cdp: bool,
    video: Option<Video>,
    mut req: Request,
    gone: &CancellationToken,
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
    let spliced = match splice_websocket(upgrade, &headers, &upstream, &path, forward).await {
        Ok(spliced) => spliced,
        Err(e) if cdp => return Err(unreachable(node, e).await),
        Err(e) => return Err(e),
    };
    if let Some(a) = node.active.lock().await.as_mut() {
        a.abort = Some(spliced.abort.clone());
    }
    if gone.is_cancelled() {
        bail!(session::NEVER_CONNECTED);
    }
    session::mark_running(node, id).await?;
    tracing::info!(session = %id, cdp, headed, recording, "session started");

    let (node, id) = (node.clone(), id.to_string());
    let done = spliced.done;
    tokio::spawn(async move {
        let error = until_over(&node, &id, cdp, done).await;
        session::finish(&node, error).await;
    });
    Ok(spliced.response.map(Body::new))
}

/// Why the client could not be connected to the browser: one that is gone says more than `e`.
async fn unreachable(node: &Node, e: anyhow::Error) -> anyhow::Error {
    match tokio::time::timeout(EXIT_SHOWS, browser_exit(node)).await {
        Ok(ended) => anyhow!(ended.while_starting(NOT_STARTED).await),
        Err(_) => e,
    }
}

/// Waits until the session is over, and says what went wrong, if anything did.
async fn until_over(
    node: &Node,
    id: &str,
    cdp: bool,
    mut done: oneshot::Receiver<SpliceEnd>,
) -> Option<String> {
    let limit = Duration::from_secs(node.cfg.max_session_secs);
    let exit = browser_exit(node);
    tokio::pin!(exit);
    let (reason, exited) = tokio::select! {
        end = &mut done => {
            let reason = match end { Ok(e) if !e.error => "client closed", _ => "connection ended" };
            let exited = match cdp {
                true => tokio::time::timeout(EXIT_SHOWS, &mut exit).await.ok(),
                false => None,
            };
            (reason, exited)
        }
        exited = &mut exit => {
            let _ = tokio::time::timeout(LAST_WORDS, &mut done).await;
            ("browser exited", Some(exited))
        }
        () = tokio::time::sleep(limit) => (session::MAX_DURATION, None),
    };
    tracing::info!(session = %id, reason, "session ended");
    match exited {
        // A browser the client closed, with `Browser.close`, ends with 0.
        Some(e) if !e.status.success() => {
            Some(e.while_serving("browser exited unexpectedly").await)
        }
        _ => (reason == session::MAX_DURATION).then(|| reason.to_string()),
    }
}

/// Resolves when the browser the node started for this session has ended by itself. Never does in
/// sessions without one, or once the session is being finished.
async fn browser_exit(node: &Node) -> Ended {
    loop {
        let ended = node
            .active
            .lock()
            .await
            .as_mut()
            .and_then(|a| a.browser.as_mut())
            .and_then(Browser::ended);
        if let Some(ended) = ended {
            return ended;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Finds Playwright's Chromium in the image.
fn chromium_binary(cfg: &Cli) -> Result<PathBuf> {
    if let Some(p) = &cfg.chromium_path {
        return Ok(p.clone());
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
    let mut child = Command::new(chromium_binary(&node.cfg)?)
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
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("cannot start Chromium")?;
    let output = child.stderr.take().map(Output::follow).unwrap_or_default();
    if let Some(a) = node.active.lock().await.as_mut() {
        a.browser = Some(Browser { child, output });
    }
    tokio::select! {
        found = read_devtools_port(&profile) => found,
        ended = browser_exit(node) => bail!(ended.while_starting(NOT_STARTED).await),
    }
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
    use super::*;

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
