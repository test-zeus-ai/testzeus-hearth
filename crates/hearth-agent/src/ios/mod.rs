//! iOS simulators on a Mac: one APFS clone of a golden simulator and one Appium (XCUITest) per
//! device. Reset deletes the used clone and makes a new one; WDA is warmed during reset.

pub mod golden;
pub mod simctl;
mod wda;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{Map, Value, json};
use tokio::process::Child;
use tokio::sync::Mutex;

use crate::appium::Appium;
use crate::config::{DevicePorts, IosConfig, Orientation, PlannedDevice};
use crate::device::{Device, DeviceMeta, Frames};
use crate::model::Platform;
use crate::process::interrupt;
use golden::{Golden, Goldens};

struct Recording {
    child: Child,
    path: PathBuf,
}

pub struct IosDevice {
    id: String,
    pool: String,
    ports: DevicePorts,
    orientation: Orientation,
    device_name: String,
    os_version: String,
    cfg: IosConfig,
    golden: Arc<Golden>,
    appium: Appium,
    log_dir: PathBuf,
    work_dir: PathBuf,
    udid: Mutex<Option<String>>,
    recording: Mutex<Option<Recording>>,
    /// When the current session's recording started; bounds the device log.
    session_started: Mutex<Option<Instant>>,
    meta: std::sync::Mutex<DeviceMeta>,
}

impl IosDevice {
    pub async fn new(
        plan: &PlannedDevice,
        cfg: &IosConfig,
        goldens: &Goldens,
        appium: Appium,
        work_dir: &Path,
    ) -> Result<Self> {
        let wanted_type = plan
            .group
            .device_type
            .as_deref()
            .context("no device_type")?;
        let wanted_rt = plan.group.runtime.as_deref().context("no runtime")?;
        let device_type = simctl::device_type(wanted_type).await?;
        let runtime = simctl::runtime(wanted_rt).await?;
        let golden = goldens.get(
            &device_type,
            &runtime,
            &golden::GoldenSetup {
                settle: Duration::from_secs(cfg.golden_settle_secs),
                boot_timeout: Duration::from_secs(cfg.boot_timeout_secs),
            },
        );
        let meta = DeviceMeta {
            device_name: device_type.name.clone(),
            os_version: runtime.version.clone(),
            appium_url: appium.url(),
            caps: Map::new(),
        };
        Ok(Self {
            id: plan.id.clone(),
            pool: plan.group.pool.clone(),
            ports: plan.ports,
            orientation: plan.group.orientation(),
            device_name: device_type.name,
            os_version: runtime.version,
            cfg: cfg.clone(),
            golden,
            appium,
            log_dir: work_dir.join("logs"),
            work_dir: work_dir.to_path_buf(),
            udid: Mutex::new(None),
            recording: Mutex::new(None),
            session_started: Mutex::new(None),
            meta: std::sync::Mutex::new(meta),
        })
    }

    fn caps(&self, udid: &str) -> Map<String, Value> {
        let mut v = json!({
            "platformName": "iOS",
            "appium:automationName": "XCUITest",
            "appium:udid": udid,
            "appium:deviceName": self.device_name,
            "appium:platformVersion": self.os_version,
            "appium:wdaLocalPort": self.ports.wda,
            "appium:mjpegServerPort": self.ports.mjpeg,
            "appium:isHeadless": true,
            "appium:settings": { "mjpegFixOrientation": true },
        });
        if let Some(dd) = self.cfg.wda_derived_data.as_ref().filter(|d| d.is_dir()) {
            v["appium:usePrebuiltWDA"] = json!(true);
            v["appium:derivedDataPath"] = json!(dd.to_string_lossy());
        }
        v.as_object().cloned().unwrap_or_default()
    }

    async fn current_udid(&self) -> Result<String> {
        self.udid
            .lock()
            .await
            .clone()
            .context("the simulator is not running")
    }

    /// Throws away the current clone (if any) and brings up a fresh one with WDA warm.
    async fn fresh_clone(&self) -> Result<()> {
        if let Err(e) = self.appium.end_all_sessions().await {
            tracing::debug!(device = %self.id, error = %e, "no Appium sessions to end");
        }
        self.drop_clone().await;
        let name = golden::clone_name(&self.id);
        for stale in simctl::find_by_name(&name).await? {
            tracing::info!(device = %self.id, udid = %stale.udid, "deleting a stale clone");
            let _ = simctl::shutdown(&stale.udid).await;
            simctl::delete(&stale.udid).await?;
        }
        let started = Instant::now();
        let udid = self.golden.make_clone(&name).await?;
        *self.udid.lock().await = Some(udid.clone());
        let caps = self.caps(&udid);
        if let Ok(mut m) = self.meta.lock() {
            m.caps = caps.clone();
        }
        simctl::boot(&udid, Duration::from_secs(self.cfg.boot_timeout_secs)).await?;
        self.appium.ensure_running().await?;
        let timeout = Duration::from_secs(self.cfg.wda_launch_timeout_secs);
        wda::warm_up(&self.appium, &caps, self.orientation, timeout).await?;
        tracing::info!(device = %self.id, %udid, secs = started.elapsed().as_secs(), "clone ready");
        Ok(())
    }

    async fn drop_clone(&self) {
        let Some(old) = self.udid.lock().await.take() else {
            return;
        };
        let _ = simctl::shutdown(&old).await;
        match simctl::delete(&old).await {
            Ok(()) => self.golden.clone_deleted().await,
            Err(e) => {
                tracing::warn!(device = %self.id, udid = %old, error = %e, "cannot delete clone")
            }
        }
    }

    async fn unpack_app(&self, file: &Path) -> Result<(PathBuf, PathBuf)> {
        let dir = self.work_dir.join("unpacked").join(format!(
            "{}-{}",
            self.id,
            hearth_core::auth::random_token(4)
        ));
        let (zip, out) = (file.to_path_buf(), dir.clone());
        tokio::task::spawn_blocking(move || crate::unzip::extract(&zip, &out))
            .await
            .context("unzip task failed")??;
        let app = crate::unzip::find_app_bundle(&dir)?;
        Ok((dir, app))
    }
}

#[async_trait]
impl Device for IosDevice {
    fn id(&self) -> &str {
        &self.id
    }
    fn pool(&self) -> &str {
        &self.pool
    }
    fn platform(&self) -> Platform {
        Platform::Ios
    }
    fn meta(&self) -> DeviceMeta {
        self.meta.lock().map(|m| m.clone()).unwrap_or_default()
    }

    async fn boot(&self) -> Result<()> {
        tokio::fs::create_dir_all(&self.log_dir).await?;
        self.fresh_clone().await
    }

    async fn install_app(&self, app: &Path) -> Result<Map<String, Value>> {
        let udid = self.current_udid().await?;
        let (dir, bundle) = self.unpack_app(app).await?;
        let result = async {
            simctl::install(&udid, &bundle).await?;
            simctl::bundle_id(&bundle).await
        }
        .await;
        let _ = tokio::fs::remove_dir_all(&dir).await;
        let mut caps = Map::new();
        caps.insert("appium:bundleId".into(), json!(result?));
        Ok(caps)
    }

    async fn start_recording(&self, dir: &Path) -> Result<()> {
        let udid = self.current_udid().await?;
        let path = dir.join("video.mp4");
        let child = simctl::record_video(&udid, &path, &dir.join("recorder.log"))?;
        *self.recording.lock().await = Some(Recording { child, path });
        *self.session_started.lock().await = Some(Instant::now());
        Ok(())
    }

    async fn stop_recording(&self) -> Result<Option<PathBuf>> {
        let Some(mut rec) = self.recording.lock().await.take() else {
            return Ok(None);
        };
        interrupt(&mut rec.child, Duration::from_secs(30)).await?;
        let size = tokio::fs::metadata(&rec.path)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        if size == 0 {
            bail!("nothing was recorded");
        }
        Ok(Some(rec.path))
    }

    async fn collect_log(&self, dir: &Path) -> Result<Option<PathBuf>> {
        let udid = self.current_udid().await?;
        let path = dir.join("device.log");
        let secs = self
            .session_started
            .lock()
            .await
            .take()
            .map_or(300, |t| t.elapsed().as_secs() + 5);
        simctl::log_show(&udid, secs, &path).await?;
        Ok(Some(path))
    }

    async fn reset(&self) -> Result<()> {
        self.fresh_clone().await
    }

    async fn frames(&self) -> Result<Frames> {
        let url = format!("http://127.0.0.1:{}", self.ports.mjpeg);
        let resp = reqwest::Client::new()
            .get(&url)
            .send()
            .await
            .with_context(|| format!("WDA MJPEG server at {url} is not answering"))?;
        Ok(crate::mjpeg::parse_stream(resp.bytes_stream()).boxed())
    }

    async fn shutdown(&self) {
        if let Some(mut rec) = self.recording.lock().await.take() {
            let _ = interrupt(&mut rec.child, Duration::from_secs(10)).await;
        }
        self.appium.stop().await;
        self.drop_clone().await;
    }
}

/// Deletes every simulator this agent made (clones, then goldens when `goldens` is set).
pub async fn cleanup(goldens: bool) -> Result<Vec<String>> {
    let mine: Vec<_> = simctl::devices()
        .await?
        .into_iter()
        .filter(|d| d.name.starts_with(golden::NAME_PREFIX))
        .collect();
    let golden_prefix = format!("{}golden-", golden::NAME_PREFIX);
    let (gold, clones): (Vec<_>, Vec<_>) = mine
        .into_iter()
        .partition(|d| d.name.starts_with(&golden_prefix));
    let mut deleted = Vec::new();
    for d in clones
        .iter()
        .chain(if goldens { gold.iter() } else { [].iter() })
    {
        let _ = simctl::shutdown(&d.udid).await;
        simctl::delete(&d.udid).await?;
        deleted.push(format!("{} ({})", d.name, d.udid));
    }
    Ok(deleted)
}
