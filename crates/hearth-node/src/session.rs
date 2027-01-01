//! The one session a pod serves: starting it, stopping it on request, and finishing it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{Result, bail};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use hearth_core::model::Video;
use hearth_core::store::now_ms;
use tokio::task::AbortHandle;
use tokio_util::sync::CancellationToken;

use crate::process::Browser;
use crate::{Node, display, forbidden, webdriver};

/// The error of a session whose client was gone before it began.
pub const NEVER_CONNECTED: &str = "the client never connected";
/// The error of a session that ran into the pool's time limit.
pub const MAX_DURATION: &str = "max duration reached";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Serving(String),
    Finished,
}

/// What a running session holds.
pub struct Active {
    pub id: String,
    pub out_dir: PathBuf,
    pub recorder: Option<display::Recorder>,
    /// A browser the node launched itself (CDP sessions).
    pub browser: Option<Browser>,
    /// Cuts a spliced WebSocket.
    pub abort: Option<AbortHandle>,
    /// The WebDriver's own session id.
    pub driver_session: Option<String>,
    pub last_activity: Arc<AtomicU64>,
    /// The error the session ends with, or none if it went well. Set by what ended it first:
    /// closing the browser takes a while, and can look like another end meanwhile.
    outcome: OnceLock<Option<String>>,
}

/// Claims the pod for session `id`. `check_claim` makes sure the gateway leased it for this id.
pub async fn begin(node: &Arc<Node>, id: &str, check_claim: bool) -> Result<PathBuf> {
    if check_claim {
        let claimed = node.farm.heartbeat().await?;
        if claimed.session.as_deref() != Some(id) {
            bail!("this pod was not claimed for session {id}");
        }
    }
    {
        let mut phase = node.phase.lock().await;
        if *phase != Phase::Idle {
            bail!("this pod already served a session");
        }
        *phase = Phase::Serving(id.to_string());
    }
    let out_dir = node.cfg.work_dir.join(id);
    tokio::fs::create_dir_all(&out_dir).await?;
    *node.active.lock().await = Some(Active {
        id: id.to_string(),
        out_dir: out_dir.clone(),
        recorder: None,
        browser: None,
        abort: None,
        driver_session: None,
        last_activity: Arc::new(AtomicU64::new(now_ms())),
        outcome: OnceLock::new(),
    });
    Ok(out_dir)
}

/// Runs `work` to its end even if the client goes away meanwhile. A request's handler is dropped
/// with its connection, and a session dropped half-way would never end. `work` is told when that
/// happens.
pub async fn outlive_client<Fut>(work: impl FnOnce(CancellationToken) -> Fut) -> Response
where
    Fut: Future<Output = Response> + Send + 'static,
{
    let gone = CancellationToken::new();
    let guard = gone.clone().drop_guard();
    let response = tokio::spawn(work(gone)).await;
    guard.disarm();
    response.unwrap_or_else(|e| {
        tracing::error!(error = %e, "a request failed");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })
}

/// Only a headed browser has something to record, and only if the client did not turn it off.
fn should_record(headed: bool, video: Option<Video>) -> bool {
    headed && video.unwrap_or_default() == Video::On
}

/// Starts recording if there is something to record. Answers whether it did.
pub async fn record(node: &Arc<Node>, headed: bool, video: Option<Video>) -> Result<bool> {
    if !should_record(headed, video) {
        return Ok(false);
    }
    let mut active = node.active.lock().await;
    if let Some(a) = active.as_mut() {
        a.recorder = Some(display::Recorder::start(&node.cfg.display, &a.out_dir)?);
    }
    Ok(true)
}

/// Tells the farm that the client has its browser. Fails if the session was stopped while that
/// browser started.
pub async fn mark_running(node: &Arc<Node>, id: &str) -> Result<()> {
    if *node.phase.lock().await != Phase::Serving(id.to_string()) {
        bail!("this session has ended");
    }
    node.farm.running(id).await
}

pub async fn touch(node: &Arc<Node>) {
    if let Some(a) = node.active.lock().await.as_ref() {
        a.last_activity.store(now_ms(), Ordering::Relaxed);
    }
}

/// Milliseconds since the session last did anything.
pub async fn idle_for(node: &Arc<Node>) -> u64 {
    match node.active.lock().await.as_ref() {
        Some(a) => now_ms().saturating_sub(a.last_activity.load(Ordering::Relaxed)),
        None => 0,
    }
}

/// Records the outcome, retrying while the gateway is briefly away (a restart, a rollout).
async fn finish_with_retries(
    node: &Node,
    id: &str,
    error: Option<&str>,
    artifact_error: Option<&str>,
) -> Result<()> {
    let mut delay = Duration::from_secs(1);
    for attempt in 1..=6 {
        match node.farm.finish(id, error, artifact_error).await {
            Ok(()) => return Ok(()),
            Err(e) if attempt == 6 => return Err(e),
            Err(e) => {
                tracing::warn!(session = %id, attempt, error = %format!("{e:#}"), "finish failed; retrying")
            }
        }
        tokio::time::sleep(delay).await;
        delay *= 2;
    }
    Ok(())
}

/// `POST /stop`: the gateway asks to end the session (someone pressed Stop).
pub async fn stop(State(node): State<Arc<Node>>, headers: HeaderMap) -> Response {
    if !node.authorized(&headers) {
        return forbidden();
    }
    if !matches!(*node.phase.lock().await, Phase::Serving(_)) {
        return StatusCode::CONFLICT.into_response();
    }
    tokio::spawn(async move { end(&node, "stopped by a user").await });
    StatusCode::ACCEPTED.into_response()
}

/// Decides how the session ends, unless something else ended it before.
pub async fn settle(node: &Node, error: Option<String>) {
    if let Some(a) = node.active.lock().await.as_ref() {
        a.outcome.get_or_init(|| error);
    }
}

/// Ends the session from the farm's side: closes the driver's session if there is one, so that the
/// browser closes cleanly, and finishes.
pub async fn end(node: &Arc<Node>, error: &str) {
    settle(node, Some(error.to_string())).await;
    webdriver::end_driver_session(node).await;
    finish(node, Some(error.to_string())).await;
}

/// Ends the session: stops the browser and recording, uploads artifacts, records the outcome and
/// tells the node to exit. Safe to call more than once; only the first call does anything. `error`
/// counts unless the outcome was settled before.
pub async fn finish(node: &Arc<Node>, error: Option<String>) {
    {
        let mut phase = node.phase.lock().await;
        if *phase == Phase::Finished {
            return;
        }
        *phase = Phase::Finished;
    }
    let Some(mut active) = node.active.lock().await.take() else {
        node.exit.cancel();
        return;
    };
    let id = active.id.clone();
    let error = active.outcome.take().unwrap_or(error);
    if let Some(abort) = active.abort.take() {
        abort.abort();
    }
    let mut lost = Vec::new();
    if let Some(r) = active.recorder.take()
        && !r.stop().await
    {
        lost.push("video.mp4 was not saved: nothing was recorded".to_string());
    }
    if let Some(mut b) = active.browser.take() {
        let _ = b.child.kill().await;
    }
    let uploads = node.farm.upload_dir(&id, &active.out_dir).await;
    lost.extend(uploads.lost);
    let artifact_error = (!lost.is_empty()).then(|| lost.join("; "));
    match &artifact_error {
        None => tracing::info!(session = %id, artifacts = ?uploads.stored, "artifacts uploaded"),
        Some(e) => tracing::error!(session = %id, error = %e, "artifact upload failed"),
    }
    let recorded =
        finish_with_retries(node, &id, error.as_deref(), artifact_error.as_deref()).await;
    if let Err(e) = recorded {
        tracing::error!(session = %id, error = %format!("{e:#}"), "cannot record the session outcome");
    }
    tracing::info!(session = %id, failed = error.is_some(), "session finished");
    node.exit.cancel();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_a_headed_browser_unless_told_not_to() {
        assert!(should_record(true, None));
        assert!(should_record(true, Some(Video::On)));
        assert!(!should_record(true, Some(Video::Off)));
        assert!(!should_record(false, None));
        assert!(!should_record(false, Some(Video::Off)));
    }
}
