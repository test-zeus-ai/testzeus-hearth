//! The agent: device slots, their state machine, prepare/release and the heartbeat.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{Map, Value};
use tokio::sync::{Mutex, Notify};

use crate::apps::AppCache;
use crate::device::{Device, Frames};
use crate::gateway::Gateway;
use crate::model::{DeviceReport, DeviceState, Event, Heartbeat, PrepareRequest, merge_caps};

/// Settings the agent core needs (the rest of the config belongs to the device backends).
#[derive(Debug, Clone)]
pub struct AgentOptions {
    pub host: String,
    pub agent_url: String,
    pub work_dir: PathBuf,
    pub heartbeat: Duration,
    pub app_cache_entries: usize,
    /// How often failed devices are brought back.
    pub recover_every: Duration,
}

struct SlotState {
    state: DeviceState,
    session: Option<String>,
    /// The session most recently released, so a repeated release is answered with 202.
    released: Option<String>,
}

pub struct Slot {
    pub device: Arc<dyn Device>,
    st: Mutex<SlotState>,
}

/// An error with the HTTP status the gateway should see.
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

pub struct Agent {
    pub opts: AgentOptions,
    /// The secret the gateway must present when it calls this agent.
    pub token: String,
    gateway: Gateway,
    apps: AppCache,
    slots: Vec<Arc<Slot>>,
    changed: Notify,
}

impl Agent {
    pub fn new(opts: AgentOptions, gateway: Gateway, devices: Vec<Arc<dyn Device>>) -> Arc<Self> {
        let slots = devices
            .into_iter()
            .map(|device| {
                Arc::new(Slot {
                    device,
                    st: Mutex::new(SlotState {
                        state: DeviceState::Booting,
                        session: None,
                        released: None,
                    }),
                })
            })
            .collect();
        Arc::new(Self {
            token: hearth_core::auth::random_token(32),
            apps: AppCache::new(opts.work_dir.join("apps"), opts.app_cache_entries),
            opts,
            gateway,
            slots,
            changed: Notify::new(),
        })
    }

    /// Boots every device and starts the heartbeat and recovery loops.
    pub fn start(self: &Arc<Self>) {
        for slot in &self.slots {
            let (agent, slot) = (self.clone(), slot.clone());
            tokio::spawn(async move { agent.boot(&slot).await });
        }
        tokio::spawn(self.clone().heartbeat_loop());
        tokio::spawn(self.clone().recover_loop());
    }

    fn slot(&self, id: &str) -> Result<&Arc<Slot>, ApiError> {
        self.slots
            .iter()
            .find(|s| s.device.id() == id)
            .ok_or_else(|| ApiError::new(404, format!("no device {id} on this agent")))
    }

    async fn apply(&self, slot: &Slot, event: Event) -> Option<DeviceState> {
        let mut st = slot.st.lock().await;
        let next = st.state.next(event)?;
        if next != st.state {
            tracing::info!(device = slot.device.id(), from = ?st.state, to = ?next, "state");
        }
        st.state = next;
        drop(st);
        self.changed.notify_one();
        Some(next)
    }

    async fn boot(&self, slot: &Slot) {
        let id = slot.device.id().to_string();
        match slot.device.boot().await {
            Ok(()) => {
                self.apply(slot, Event::BootOk).await;
            }
            Err(e) => {
                tracing::error!(device = %id, error = format!("{e:#}"), "boot failed");
                self.apply(slot, Event::BootFailed).await;
            }
        }
    }

    /// Leases the device for a session, installs the app and starts recording.
    pub async fn prepare(
        self: &Arc<Self>,
        id: &str,
        req: PrepareRequest,
    ) -> Result<Map<String, Value>, ApiError> {
        check_session_id(&req.session)?;
        let slot = self.slot(id)?.clone();
        {
            let mut st = slot.st.lock().await;
            let Some(next) = st.state.next(Event::Lease) else {
                return Err(ApiError::new(409, format!("device {id} is {:?}", st.state)));
            };
            st.state = next;
            st.session = Some(req.session.clone());
        }
        self.changed.notify_one();
        tracing::info!(device = id, session = %req.session, "prepare");
        match self.prepare_device(&slot, &req).await {
            Ok(caps) => Ok(caps),
            Err(e) => {
                tracing::error!(device = id, error = format!("{e:#}"), "prepare failed");
                let _ = slot.device.stop_recording().await;
                self.start_reset(slot, &req.session, false).await;
                Err(ApiError::new(500, format!("prepare failed: {e:#}")))
            }
        }
    }

    async fn prepare_device(
        &self,
        slot: &Slot,
        req: &PrepareRequest,
    ) -> Result<Map<String, Value>> {
        let mut extra = Map::new();
        if let Some(app) = &req.app {
            let path = self.apps.get(&self.gateway, &app.sha256, &app.name).await?;
            extra = slot
                .device
                .install_app(&path)
                .await
                .with_context(|| format!("installing {}", app.name))?;
        }
        let dir = self.session_dir(&req.session);
        tokio::fs::create_dir_all(&dir).await?;
        slot.device.start_recording(&dir).await?;
        let meta = slot.device.meta();
        Ok(merge_caps(&[&meta.caps, &extra]))
    }

    /// Ends the session: answers at once and does the slow work in the background.
    pub async fn release(self: &Arc<Self>, id: &str, session: &str) -> Result<(), ApiError> {
        let slot = self.slot(id)?.clone();
        {
            let st = slot.st.lock().await;
            if st.released.as_deref() == Some(session) {
                return Ok(());
            }
            if st.session.as_deref() != Some(session) || st.state != DeviceState::Busy {
                return Err(ApiError::new(
                    409,
                    format!("device {id} does not hold session {session}"),
                ));
            }
        }
        self.start_reset(slot, session, true).await;
        Ok(())
    }

    /// Moves a busy slot to resetting and finishes the session in the background.
    async fn start_reset(self: &Arc<Self>, slot: Arc<Slot>, session: &str, upload: bool) {
        {
            let mut st = slot.st.lock().await;
            if let Some(next) = st.state.next(Event::Release) {
                st.state = next;
            }
            st.session = None;
            st.released = Some(session.to_string());
        }
        self.changed.notify_one();
        let (agent, session) = (self.clone(), session.to_string());
        tokio::spawn(async move { agent.finish(&slot, &session, upload).await });
    }

    async fn finish(&self, slot: &Slot, session: &str, upload: bool) {
        let id = slot.device.id().to_string();
        let dir = self.session_dir(session);
        if upload && let Err(e) = self.upload_artifacts(slot, session, &dir).await {
            tracing::warn!(device = %id, session, error = format!("{e:#}"), "artifacts");
        }
        let _ = tokio::fs::remove_dir_all(&dir).await;
        self.reset_until_done(slot).await;
    }

    async fn upload_artifacts(
        &self,
        slot: &Slot,
        session: &str,
        dir: &std::path::Path,
    ) -> Result<()> {
        tokio::fs::create_dir_all(dir).await?;
        if let Some(video) = slot.device.stop_recording().await? {
            let name = match video.extension().and_then(|e| e.to_str()) {
                Some("webm") => "video.webm",
                _ => "video.mp4",
            };
            self.gateway.upload_artifact(session, name, &video).await?;
            tracing::info!(session, name, "uploaded");
        }
        match slot.device.collect_log(dir).await {
            Ok(Some(log)) => {
                self.gateway
                    .upload_artifact(session, "device.log", &log)
                    .await?;
                tracing::info!(session, name = "device.log", "uploaded");
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(session, error = format!("{e:#}"), "no device log"),
        }
        Ok(())
    }

    async fn reset_until_done(&self, slot: &Slot) {
        let id = slot.device.id().to_string();
        for attempts in 1.. {
            match slot.device.reset().await {
                Ok(()) => {
                    self.apply(slot, Event::ResetOk).await;
                    return;
                }
                Err(e) => {
                    tracing::warn!(device = %id, attempts, error = format!("{e:#}"), "reset failed");
                    let next = self.apply(slot, Event::ResetFailed { attempts }).await;
                    if next != Some(DeviceState::Resetting) {
                        return;
                    }
                }
            }
        }
    }

    /// The local Appium URL of a device that is serving a session. Appium only listens on
    /// localhost; the gateway reaches it through this agent.
    pub async fn appium_for_session(&self, id: &str) -> Result<String, ApiError> {
        let slot = self.slot(id)?;
        let st = slot.st.lock().await;
        if st.session.is_none() {
            return Err(ApiError::new(409, format!("device {id} has no session")));
        }
        Ok(slot.device.meta().appium_url)
    }

    pub async fn frames(&self, id: &str) -> Result<Frames, ApiError> {
        let slot = self.slot(id)?;
        slot.device
            .frames()
            .await
            .map_err(|e| ApiError::new(502, format!("no live view: {e:#}")))
    }

    fn session_dir(&self, session: &str) -> PathBuf {
        self.opts.work_dir.join("sessions").join(session)
    }

    pub async fn heartbeat_body(&self) -> Heartbeat {
        let mut devices = Vec::with_capacity(self.slots.len());
        for slot in &self.slots {
            let st = slot.st.lock().await;
            let meta = slot.device.meta();
            devices.push(DeviceReport {
                id: slot.device.id().to_string(),
                pool: slot.device.pool().to_string(),
                platform: slot.device.platform(),
                device_name: meta.device_name,
                os_version: meta.os_version,
                state: st.state,
                appium_url: meta.appium_url,
                caps: meta.caps,
                session: st.session.clone(),
            });
        }
        Heartbeat {
            host: self.opts.host.clone(),
            agent_url: self.opts.agent_url.clone(),
            agent_token: self.token.clone(),
            devices,
        }
    }

    async fn heartbeat_loop(self: Arc<Self>) {
        let mut failing = false;
        loop {
            let body = self.heartbeat_body().await;
            match self.gateway.heartbeat(&body).await {
                Ok(()) if failing => {
                    tracing::info!("heartbeat back");
                    failing = false;
                }
                Ok(()) => {}
                Err(e) if !failing => {
                    tracing::warn!(error = format!("{e:#}"), "heartbeat failed");
                    failing = true;
                }
                Err(_) => {}
            }
            tokio::select! {
                _ = tokio::time::sleep(self.opts.heartbeat) => {}
                _ = self.changed.notified() => {}
            }
        }
    }

    async fn recover_loop(self: Arc<Self>) {
        loop {
            tokio::time::sleep(self.opts.recover_every).await;
            for slot in &self.slots {
                if self.apply(slot, Event::Recover).await.is_none() {
                    continue;
                }
                tracing::info!(
                    device = slot.device.id(),
                    "trying to bring a failed device back"
                );
                match slot.device.boot().await {
                    Ok(()) => self.apply(slot, Event::ResetOk).await,
                    Err(e) => {
                        tracing::warn!(
                            device = slot.device.id(),
                            error = format!("{e:#}"),
                            "still failing"
                        );
                        let attempts = crate::model::MAX_RESET_ATTEMPTS;
                        self.apply(slot, Event::ResetFailed { attempts }).await
                    }
                };
            }
        }
    }

    pub async fn shutdown(&self) {
        for slot in &self.slots {
            slot.device.shutdown().await;
        }
    }
}

/// Session ids end up in paths and URLs, so only a safe alphabet is accepted.
pub fn check_session_id(s: &str) -> Result<(), ApiError> {
    let ok = !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if ok {
        Ok(())
    } else {
        Err(ApiError::new(
            400,
            "session id must be 1-128 of [A-Za-z0-9_-]",
        ))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn session_ids() {
        assert!(super::check_session_id("abc-123_X").is_ok());
        assert!(super::check_session_id("../x").is_err());
        assert!(super::check_session_id("").is_err());
        assert!(super::check_session_id(&"a".repeat(129)).is_err());
    }
}
