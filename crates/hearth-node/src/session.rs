//! The one session a pod serves: starting it, stopping it on request, and finishing it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Result, bail};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use hearth_core::model::SessionState;
use hearth_core::store::now_ms;
use tokio::process::Child;
use tokio::task::AbortHandle;

use crate::{Node, artifacts, display, forbidden};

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
        let claimed = node.store.pod(&node.cfg.pod_name).await?;
        if claimed.and_then(|p| p.session).as_deref() != Some(id) {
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

/// Starts recording if the browser is headed.
pub async fn record(node: &Arc<Node>, headed: bool) -> Result<()> {
    if !headed {
        return Ok(());
    }
    let mut active = node.active.lock().await;
    if let Some(a) = active.as_mut() {
        a.recorder = Some(display::Recorder::start(&node.cfg.display, &a.out_dir)?);
    }
    Ok(())
}

pub async fn mark_running(node: &Arc<Node>, id: &str) -> Result<()> {
    node.store
        .update_session(
            id,
            &[
                ("state", SessionState::Running.as_str().into()),
                ("startedMs", now_ms().to_string()),
            ],
        )
        .await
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
    let _ = node
        .store
        .set_session_state(&id, SessionState::Finishing)
        .await;
    if let Some(abort) = active.abort.take() {
        abort.abort();
    }
    if let Some(r) = active.recorder.take() {
        r.stop().await;
    }
    if let Some(mut b) = active.browser.take() {
        let _ = b.kill().await;
    }
    let mut fields = vec![("endedMs", now_ms().to_string())];
    match upload(node, &id, &active.out_dir).await {
        Ok(Some((prefix, names))) => {
            fields.push(("artifactPrefix", prefix));
            fields.push((
                "artifacts",
                serde_json::to_string(&names).unwrap_or_default(),
            ));
        }
        Ok(None) => {}
        Err(e) => {
            tracing::error!(session = %id, error = %format!("{e:#}"), "artifact upload failed")
        }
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
    if let Err(e) = node.store.update_session(&id, &fields).await {
        tracing::error!(session = %id, error = %e, "cannot record the session outcome");
    }
    if let Some(s) = node.store.session(&id).await.ok().flatten() {
        let _ = node.store.release_team_slot(&s.team).await;
    }
    let _ = node
        .store
        .finish_pod(&node.cfg.pool, &node.cfg.pod_name)
        .await;
    tracing::info!(session = %id, state = state.as_str(), "session finished");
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
