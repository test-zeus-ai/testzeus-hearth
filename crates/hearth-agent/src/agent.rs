//! The agent: device slots, their state machine, prepare/release and the heartbeat.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use async_trait::async_trait;
use hearth_core::hosts::{HostFacts, PlanGroup};
use hearth_core::upload::Uploaded;
use serde_json::{Map, Value};
use tokio::sync::{Mutex, Notify};

use crate::apps::AppCache;
use crate::config::{DeviceGroup, PlannedDevice, PortBases};
use crate::device::{Device, Frames};
use crate::gateway::{Gateway, HeartbeatError};
use crate::model::{
    DeviceReport, DeviceState, Event, Heartbeat, Platform, PrepareRequest, merge_caps,
};
use crate::unsent::Unsent;

/// Builds devices for a plan the farm sends (hosts added from the farm).
#[async_trait]
pub trait DeviceFactory: Send + Sync {
    async fn build(&self, planned: &PlannedDevice) -> Result<Arc<dyn Device>>;
    /// What this host can run, for the farm's host page.
    async fn facts(&self) -> HostFacts;
}

/// How long a pool waits before trying again after a device failed to build.
const BUILD_BACKOFF: Duration = Duration::from_secs(60);
/// Heartbeats between two reports of the host's facts.
const FACTS_EVERY: u32 = 20;
/// Refused heartbeats in a row after which a farm-managed host stops its devices.
const REVOKED_AFTER: u32 = 3;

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
    /// For devices made from the farm's plan: what they are and their port index.
    planned: Option<(DeviceGroup, u16)>,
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
    unsent: Unsent,
    slots: std::sync::Mutex<Vec<Arc<Slot>>>,
    changed: Notify,
    factory: Option<Arc<dyn DeviceFactory>>,
    ports: PortBases,
    /// Devices being built for the plan: id → (pool, port index).
    building: std::sync::Mutex<HashMap<String, (String, u16)>>,
    /// Pools whose last build failed, and when.
    build_failed: std::sync::Mutex<HashMap<String, Instant>>,
}

impl Agent {
    /// An agent with a fixed set of devices (from its config file).
    pub fn new(opts: AgentOptions, gateway: Gateway, devices: Vec<Arc<dyn Device>>) -> Arc<Self> {
        Self::build(opts, gateway, devices, None, PortBases::default())
    }

    /// An agent whose devices come from the farm's plan.
    pub fn managed(
        opts: AgentOptions,
        gateway: Gateway,
        factory: Arc<dyn DeviceFactory>,
        ports: PortBases,
    ) -> Arc<Self> {
        Self::build(opts, gateway, Vec::new(), Some(factory), ports)
    }

    fn build(
        opts: AgentOptions,
        gateway: Gateway,
        devices: Vec<Arc<dyn Device>>,
        factory: Option<Arc<dyn DeviceFactory>>,
        ports: PortBases,
    ) -> Arc<Self> {
        let slots = devices.into_iter().map(|d| new_slot(d, None)).collect();
        Arc::new(Self {
            token: hearth_core::auth::random_token(32),
            apps: AppCache::new(opts.work_dir.join("apps"), opts.app_cache_entries),
            unsent: Unsent::new(opts.work_dir.join("unsent")),
            opts,
            gateway,
            slots: std::sync::Mutex::new(slots),
            changed: Notify::new(),
            factory,
            ports,
            building: std::sync::Mutex::new(HashMap::new()),
            build_failed: std::sync::Mutex::new(HashMap::new()),
        })
    }

    /// Boots every device and starts the heartbeat and recovery loops.
    pub fn start(self: &Arc<Self>) {
        for slot in self.slots() {
            let agent = self.clone();
            tokio::spawn(async move { agent.boot(&slot).await });
        }
        tokio::spawn(self.clone().heartbeat_loop());
        tokio::spawn(self.clone().recover_loop());
    }

    /// The devices right now.
    pub fn slots(&self) -> Vec<Arc<Slot>> {
        self.slots.lock().expect("slots lock").clone()
    }

    fn slot(&self, id: &str) -> Result<Arc<Slot>, ApiError> {
        self.slots()
            .into_iter()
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
        let slot = self.slot(id)?;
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
        let slot = self.slot(id)?;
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
        let lost = match upload {
            true => self.upload_artifacts(slot, session, &dir).await,
            false => Vec::new(),
        };
        if !lost.is_empty() {
            let error = lost.join("; ");
            tracing::error!(device = %id, session, error, "artifact upload failed");
            if let Err(e) = self.gateway.report_lost(session, &error).await {
                tracing::warn!(
                    session,
                    error = format!("{e:#}"),
                    "cannot report the lost files"
                );
            }
            self.unsent.keep(&dir, session).await;
        }
        let _ = tokio::fs::remove_dir_all(&dir).await;
        self.reset_until_done(slot).await;
    }

    /// Uploads the recording and the device's log. Each is tried even if the other fails; what
    /// was lost comes back as one sentence each.
    async fn upload_artifacts(
        &self,
        slot: &Slot,
        session: &str,
        dir: &std::path::Path,
    ) -> Vec<String> {
        let mut lost = Vec::new();
        if let Err(e) = tokio::fs::create_dir_all(dir).await {
            tracing::warn!(session, error = %e, "cannot make the session's directory");
        }
        match slot.device.stop_recording().await {
            Ok(Some(video)) => {
                let name = match video.extension().and_then(|e| e.to_str()) {
                    Some("webm") => "video.webm",
                    _ => "video.mp4",
                };
                lost.extend(self.upload(session, name, &video).await);
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(session, error = format!("{e:#}"), "no recording");
                lost.push("the video was not saved: the recording failed".to_string());
            }
        }
        match slot.device.collect_log(dir).await {
            Ok(Some(log)) => lost.extend(self.upload(session, "device.log", &log).await),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(session, error = format!("{e:#}"), "no device log");
                lost.push("device.log was not saved: the device did not give it".to_string());
            }
        }
        lost
    }

    /// Uploads one file and deletes it, unless it was lost; then it returns what went wrong.
    async fn upload(&self, session: &str, name: &str, file: &std::path::Path) -> Option<String> {
        match self.gateway.upload_artifact(session, name, file).await {
            Ok(Uploaded::Stored) => tracing::info!(session, name, "uploaded"),
            Ok(Uploaded::NotKept) => tracing::info!(session, name, "the farm keeps no such file"),
            Err(lost) => return Some(lost),
        }
        if let Err(e) = tokio::fs::remove_file(file).await {
            tracing::warn!(session, name, error = %e, "cannot delete the uploaded file");
        }
        None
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
        let slots = self.slots();
        let mut devices = Vec::with_capacity(slots.len());
        for slot in &slots {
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
            facts: None,
        }
    }

    async fn heartbeat_loop(self: Arc<Self>) {
        let mut failing = false;
        let mut beats: u32 = 0;
        let mut revoked: u32 = 0;
        loop {
            let mut body = self.heartbeat_body().await;
            if beats.is_multiple_of(FACTS_EVERY)
                && let Some(f) = &self.factory
            {
                body.facts = Some(f.facts().await);
            }
            beats = beats.wrapping_add(1);
            match self.gateway.heartbeat(&body).await {
                Ok(reply) => {
                    if failing {
                        tracing::info!("heartbeat back");
                        failing = false;
                    }
                    revoked = 0;
                    follow_farm_telemetry(&reply);
                    self.follow_release_orders(&reply.release).await;
                    if reply.managed && self.factory.is_some() {
                        self.reconcile(&reply.plan).await;
                    }
                }
                Err(HeartbeatError::Revoked) if self.factory.is_some() => {
                    revoked += 1;
                    if revoked == REVOKED_AFTER {
                        tracing::error!(
                            "the farm no longer knows this host (removed, or reconnected with a new join code); stopping its devices. Run `hearth-agent uninstall` to remove the agent, or join again"
                        );
                        self.reconcile(&[]).await;
                    }
                }
                Err(e) if !failing => {
                    tracing::warn!(error = %e, "heartbeat failed");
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

    /// Gives back sessions the farm ended while its release call was lost, so the device uploads
    /// its recording and resets instead of staying busy for good. Orders for a session the
    /// device does not hold (already released, or never ours) are ignored.
    async fn follow_release_orders(self: &Arc<Self>, orders: &[crate::model::ReleaseOrder]) {
        for o in orders {
            let holds = match self.slot(&o.device) {
                Ok(slot) => {
                    let st = slot.st.lock().await;
                    st.state == DeviceState::Busy && st.session.as_deref() == Some(&o.session)
                }
                Err(_) => false,
            };
            if !holds {
                continue;
            }
            tracing::warn!(
                device = %o.device,
                session = %o.session,
                "the farm ended this session but its release never arrived; releasing"
            );
            if let Err(e) = self.release(&o.device, &o.session).await {
                tracing::warn!(device = %o.device, session = %o.session, error = %e.message, "release order");
            }
        }
    }

    async fn recover_loop(self: Arc<Self>) {
        loop {
            self.unsent.prune().await;
            tokio::time::sleep(self.opts.recover_every).await;
            for slot in &self.slots() {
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
        for slot in &self.slots() {
            slot.device.shutdown().await;
        }
    }

    /// Makes the devices match the farm's plan: builds missing ones, retires extra idle ones.
    /// Busy devices are retired on a later heartbeat, once their session ends.
    pub async fn reconcile(self: &Arc<Self>, plan: &[PlanGroup]) {
        let Some(factory) = self.factory.clone() else {
            return;
        };
        let desired: Vec<DeviceGroup> = plan.iter().filter_map(to_group).collect();
        let slots = self.slots();
        let mut keep: Vec<Arc<Slot>> = Vec::new();
        for slot in &slots {
            let Some((group, _)) = &slot.planned else {
                continue;
            };
            if desired.iter().any(|d| same_kind(d, group)) {
                keep.push(slot.clone());
            } else {
                self.retire(slot.clone()).await;
            }
        }
        for group in &desired {
            let mine: Vec<&Arc<Slot>> = keep
                .iter()
                .filter(|s| s.planned.as_ref().is_some_and(|(g, _)| same_kind(g, group)))
                .collect();
            let mut alive = Vec::new();
            for s in &mine {
                if s.st.lock().await.state != DeviceState::Retiring {
                    alive.push(*s);
                }
            }
            let building = self
                .building
                .lock()
                .expect("building lock")
                .values()
                .filter(|(p, _)| *p == group.pool)
                .count();
            let have = alive.len() + building;
            let want = usize::from(group.count);
            if have < want {
                let backing_off = self
                    .build_failed
                    .lock()
                    .expect("build_failed lock")
                    .get(&group.pool)
                    .is_some_and(|t| t.elapsed() < BUILD_BACKOFF);
                if !backing_off {
                    for _ in have..want {
                        self.add(factory.clone(), group.clone());
                    }
                }
            } else if alive.len() > want.saturating_sub(building) {
                // Retire the highest-numbered idle ones first.
                let extra = alive.len() - want.saturating_sub(building);
                let mut by_id: Vec<&Arc<Slot>> = alive.clone();
                by_id.sort_by_key(|s| std::cmp::Reverse(device_number(s.device.id())));
                let mut retired = 0;
                for s in by_id {
                    if retired == extra {
                        break;
                    }
                    if self.retire((*s).clone()).await {
                        retired += 1;
                    }
                }
            }
        }
    }

    /// Starts building one device of `group` in the background.
    fn add(self: &Arc<Self>, factory: Arc<dyn DeviceFactory>, group: DeviceGroup) {
        let (id, index) = {
            let slots = self.slots();
            let mut building = self.building.lock().expect("building lock");
            let used_ids: HashSet<String> = slots
                .iter()
                .map(|s| s.device.id().to_string())
                .chain(building.keys().cloned())
                .collect();
            let used_idx: HashSet<u16> = slots
                .iter()
                .filter_map(|s| s.planned.as_ref().map(|(_, i)| *i))
                .chain(building.values().map(|(_, i)| *i))
                .collect();
            let n = (1..)
                .find(|n| !used_ids.contains(&format!("{}-{}-{n}", self.opts.host, group.pool)))
                .expect("a free number");
            let index = (0..).find(|i| !used_idx.contains(i)).expect("a free index");
            let id = format!("{}-{}-{n}", self.opts.host, group.pool);
            building.insert(id.clone(), (group.pool.clone(), index));
            (id, index)
        };
        tracing::info!(device = %id, pool = %group.pool, "adding a device for the farm's plan");
        let planned = PlannedDevice {
            id: id.clone(),
            group: group.clone(),
            ports: self.ports.for_index(index),
        };
        let agent = self.clone();
        tokio::spawn(async move {
            let built = factory.build(&planned).await;
            agent.building.lock().expect("building lock").remove(&id);
            match built {
                Ok(device) => {
                    let slot = new_slot(device, Some((group, index)));
                    agent.slots.lock().expect("slots lock").push(slot.clone());
                    agent.changed.notify_one();
                    agent.boot(&slot).await;
                }
                Err(e) => {
                    tracing::error!(device = %id, error = format!("{e:#}"), "could not create the device; trying again in a minute");
                    agent
                        .build_failed
                        .lock()
                        .expect("build_failed lock")
                        .insert(group.pool.clone(), Instant::now());
                }
            }
        });
    }

    /// Takes an idle device out and shuts it down. False if it is busy.
    async fn retire(self: &Arc<Self>, slot: Arc<Slot>) -> bool {
        {
            let mut st = slot.st.lock().await;
            if st.state == DeviceState::Retiring {
                return true;
            }
            match st.state.next(Event::Retire) {
                Some(next) => st.state = next,
                None => return false,
            }
        }
        self.changed.notify_one();
        tracing::info!(
            device = slot.device.id(),
            "removing a device the plan no longer has"
        );
        let agent = self.clone();
        tokio::spawn(async move {
            slot.device.shutdown().await;
            agent
                .slots
                .lock()
                .expect("slots lock")
                .retain(|s| !Arc::ptr_eq(s, &slot));
            agent.changed.notify_one();
        });
        true
    }
}

fn new_slot(device: Arc<dyn Device>, planned: Option<(DeviceGroup, u16)>) -> Arc<Slot> {
    Arc::new(Slot {
        device,
        st: Mutex::new(SlotState {
            state: DeviceState::Booting,
            session: None,
            released: None,
        }),
        planned,
    })
}

/// Same pool and same kind of device; the count does not matter.
fn same_kind(a: &DeviceGroup, b: &DeviceGroup) -> bool {
    a.pool == b.pool
        && a.platform == b.platform
        && a.avd == b.avd
        && a.device_type == b.device_type
        && a.runtime == b.runtime
}

/// The trailing number of a device id (`mac-1-iphone-17-ios-27-2-3` → 3).
fn device_number(id: &str) -> u32 {
    id.rsplit('-')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

/// A plan group from the farm as the agent's device group; unknown platforms are skipped.
pub fn to_group(g: &PlanGroup) -> Option<DeviceGroup> {
    let platform = match g.platform.as_str() {
        "ios" => Platform::Ios,
        "android" => Platform::Android,
        _ => return None,
    };
    Some(DeviceGroup {
        pool: g.pool.clone(),
        platform,
        avd: g.avd.clone(),
        device_type: g.device_type.clone(),
        runtime: g.runtime.clone(),
        count: g.count,
        orientation: None,
    })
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

/// Sends telemetry only when the farm does, and never when this Mac says no
/// (`HEARTH_TELEMETRY=off` or `DO_NOT_TRACK=1` in the agent's environment).
fn follow_farm_telemetry(reply: &crate::model::HeartbeatReply) {
    use hearth_core::telemetry;
    if let Some(id) = &reply.farm_id {
        telemetry::set_farm_id(id);
    }
    let local = telemetry::Settings::from_env();
    let mut s = reply.telemetry.clone().unwrap_or(telemetry::Settings {
        enabled: false,
        ..local.clone()
    });
    s.enabled = s.enabled && local.enabled;
    telemetry::start(s);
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
