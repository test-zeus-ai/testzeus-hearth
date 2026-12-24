//! The one session a pod serves: starting it, stopping it on request, and finishing it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Result, bail};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use hearth_core::model::Video;
use hearth_core::store::now_ms;
use tokio::process::Child;
use tokio::task::AbortHandle;

use crate::{Node, display, forbidden};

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
    pub browser: Option<Child>,
    /// Cuts a spliced WebSocket.
    pub abort: Option<AbortHandle>,
    /// The WebDriver's own session id.
    pub driver_session: Option<String>,
    pub last_activity: Arc<AtomicU64>,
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
    });
    Ok(out_dir)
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

pub async fn mark_running(node: &Arc<Node>, id: &str) -> Result<()> {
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
async fn finish_with_retries(node: &Node, id: &str, error: Option<&str>) -> Result<()> {
    let mut delay = std::time::Duration::from_secs(1);
    for attempt in 1..=6 {
        match node.farm.finish(id, error).await {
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
    crate::webdriver::end_driver_session(&node).await;
    tokio::spawn(async move { finish(&node, Some("stopped by a user".into())).await });
    StatusCode::ACCEPTED.into_response()
}

/// Ends the session: stops the browser and recording, uploads artifacts, records the outcome and
/// tells the node to exit. Safe to call more than once; only the first call does anything.
pub async fn finish(node: &Arc<Node>, error: Option<String>) {
    {
        let mut phase = node.phase.lock().await;
        if *phase == Phase::Finished {
            return;
        }
        *phase = Phase::Finished;
    }
    let Some(mut active) = node.active.lock().await.take() else {
        node.exit.notify_one();
        return;
    };
    let id = active.id.clone();
    if let Some(abort) = active.abort.take() {
        abort.abort();
    }
    if let Some(r) = active.recorder.take() {
        r.stop().await;
    }
    if let Some(mut b) = active.browser.take() {
        let _ = b.kill().await;
    }
    match node.farm.upload_dir(&id, &active.out_dir).await {
        Ok(names) => tracing::info!(session = %id, artifacts = ?names, "artifacts uploaded"),
        Err(e) => {
            tracing::error!(session = %id, error = %format!("{e:#}"), "artifact upload failed")
        }
    }
    if let Err(e) = finish_with_retries(node, &id, error.as_deref()).await {
        tracing::error!(session = %id, error = %format!("{e:#}"), "cannot record the session outcome");
    }
    tracing::info!(session = %id, failed = error.is_some(), "session finished");
    node.exit.notify_one();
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
