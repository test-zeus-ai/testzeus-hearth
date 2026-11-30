//! Android emulators: one emulator and one Appium (UiAutomator2) per device, reset by loading a
//! clean Quick Boot snapshot.
//!
//! Boot: start the emulator (from the clean snapshot when there is one), wait for Android, start
//! Appium, open and close one session so the UiAutomator2 server is installed, then save the
//! clean snapshot. Reset: end leftover Appium sessions, load the snapshot, wait for Android.

mod adb;
pub mod sdk;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio::process::Child;
use tokio::sync::Mutex;

use crate::appium::Appium;
use crate::config::{AndroidConfig, PlannedDevice};
use crate::device::{Device, DeviceMeta, Frames};
use crate::model::Platform;
use crate::process::{spawn_logged, wait_until};
use adb::{Adb, Recording};
use sdk::Sdk;

/// The UiAutomator2 server packages Appium installs.
const UIA2_PACKAGES: [&str; 2] = [
    "io.appium.uiautomator2.server",
    "io.appium.uiautomator2.server.test",
];

pub struct AndroidDevice {
    id: String,
    pool: String,
    avd: String,
    /// More than one device runs this AVD, so each runs it read-only.
    shared_avd: bool,
    system_port: u16,
    console_port: u16,
    cfg: AndroidConfig,
    sdk: Sdk,
    adb: Adb,
    appium: Arc<Appium>,
    log_dir: PathBuf,
    emulator: Mutex<Option<Child>>,
    recording: Mutex<Option<Recording>>,
    meta: std::sync::Mutex<DeviceMeta>,
}

impl AndroidDevice {
    pub fn new(
        plan: &PlannedDevice,
        shared_avd: bool,
        cfg: &AndroidConfig,
        appium: Appium,
        log_dir: &Path,
    ) -> Result<Self> {
        let sdk = Sdk::locate(cfg.sdk_root.as_deref())?;
        let avd = plan
            .group
            .avd
            .clone()
            .context("android device without avd")?;
        let console_port = plan.ports.emulator_console;
        let adb = Adb {
            bin: sdk.adb(),
            serial: format!("emulator-{console_port}"),
        };
        let meta = DeviceMeta {
            device_name: avd.clone(),
            os_version: String::new(),
            appium_url: appium.url(),
            caps: Map::new(),
        };
        Ok(Self {
            id: plan.id.clone(),
            pool: plan.group.pool.clone(),
            avd,
            shared_avd,
            system_port: plan.ports.android_system,
            console_port,
            cfg: cfg.clone(),
            sdk,
            adb,
            appium: Arc::new(appium),
            log_dir: log_dir.to_path_buf(),
            emulator: Mutex::new(None),
            recording: Mutex::new(None),
            meta: std::sync::Mutex::new(meta),
        })
    }

    /// Device-owned capabilities. A client cannot point the session at another device.
    fn caps(&self, device_name: &str, os: &str) -> Map<String, Value> {
        let v = json!({
            "platformName": "Android",
            "appium:automationName": "UiAutomator2",
            "appium:udid": self.adb.serial,
            "appium:deviceName": device_name,
            "appium:platformVersion": os,
            "appium:systemPort": self.system_port,
            // Right after a snapshot restore the instrumentation can be slow to come up.
            "appium:uiautomator2ServerLaunchTimeout": 90_000,
        });
        v.as_object().cloned().unwrap_or_default()
    }

    fn snapshot_dir(&self) -> Result<PathBuf> {
        Ok(sdk::avd_dir(&self.avd)?
            .join("snapshots")
            .join(&self.cfg.snapshot))
    }

    async fn start_emulator(&self, from_snapshot: bool) -> Result<()> {
        let mut slot = self.emulator.lock().await;
        if let Some(mut old) = slot.take() {
            let _ = self.adb.emu(&["kill"]).await;
            let _ = tokio::time::timeout(Duration::from_secs(30), old.wait()).await;
            let _ = old.kill().await;
            let _ = wait_until(
                "adb to drop the old emulator",
                Duration::from_secs(30),
                Duration::from_millis(500),
                || async { !self.adb.attached().await },
            )
            .await;
        }
        if self.adb.attached().await {
            bail!("{} is already in use by another emulator", self.adb.serial);
        }
        let has_snapshot = from_snapshot && self.snapshot_dir()?.is_dir();
        let mut args: Vec<String> = vec![
            "-avd".into(),
            self.avd.clone(),
            "-port".into(),
            self.console_port.to_string(),
            "-no-audio".into(),
            "-no-boot-anim".into(),
            "-no-snapshot-save".into(),
        ];
        if !self.cfg.window {
            args.push("-no-window".into());
        }
        if self.shared_avd {
            args.push("-read-only".into());
        }
        if has_snapshot {
            args.extend(["-snapshot".into(), self.cfg.snapshot.clone()]);
        } else {
            args.push("-no-snapshot-load".into());
        }
        args.extend(self.cfg.emulator_args.iter().cloned());
        let log = self.log_dir.join(format!("emulator-{}.log", self.id));
        tracing::info!(device = %self.id, avd = %self.avd, has_snapshot, "starting emulator");
        *slot = Some(spawn_logged(self.sdk.emulator(), &args, &log)?);
        Ok(())
    }

    fn boot_timeout(&self) -> Duration {
        Duration::from_secs(self.cfg.boot_timeout_secs)
    }

    /// One UiAutomator2 session so its server apps are installed before the snapshot.
    async fn warm_up(&self) -> Result<()> {
        let caps = self.meta().caps;
        let id = self
            .appium
            .create_session(&caps, Duration::from_secs(300))
            .await
            .context("warm-up session")?;
        self.appium.delete_session(&id).await?;
        // A snapshot taken with the instrumentation still running restores a stale server.
        for pkg in UIA2_PACKAGES {
            let _ = self.adb.shell(&format!("am force-stop {pkg}")).await;
        }
        Ok(())
    }

    /// Boots once, from the clean snapshot or cold, and saves a fresh clean snapshot.
    async fn boot_once(&self, from_snapshot: bool) -> Result<()> {
        self.start_emulator(from_snapshot).await?;
        self.adb.wait_booted(self.boot_timeout()).await?;
        self.refresh_meta().await?;
        self.appium.ensure_running().await?;
        self.appium.end_all_sessions().await?;
        self.warm_up().await?;
        if self.shared_avd && self.snapshot_dir()?.is_dir() {
            // Read-only instances share the snapshot that is already there.
            return Ok(());
        }
        self.adb
            .emu(&["avd", "snapshot", "save", &self.cfg.snapshot])
            .await
            .context("saving the clean snapshot")?;
        tracing::info!(device = %self.id, snapshot = %self.cfg.snapshot, "clean snapshot saved");
        Ok(())
    }

    async fn refresh_meta(&self) -> Result<()> {
        let name = self.adb.getprop("ro.product.model").await?;
        let os = self.adb.getprop("ro.build.version.release").await?;
        let caps = self.caps(&name, &os);
        if let Ok(mut m) = self.meta.lock() {
            m.device_name = name;
            m.os_version = os;
            m.caps = caps;
        }
        Ok(())
    }

    async fn emulator_alive(&self) -> bool {
        let mut slot = self.emulator.lock().await;
        slot.as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }
}

#[async_trait]
impl Device for AndroidDevice {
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
        self.meta.lock().map(|m| m.clone()).unwrap_or_default()
    }

    async fn boot(&self) -> Result<()> {
        match self.boot_once(true).await {
            Ok(()) => Ok(()),
            Err(e) if !self.shared_avd => {
                tracing::warn!(device = %self.id, error = format!("{e:#}"), "boot from snapshot failed; cold booting");
                self.boot_once(false).await
            }
            Err(e) => Err(e),
        }
    }

    async fn install_app(&self, app: &Path) -> Result<Map<String, Value>> {
        self.adb.install(app).await?;
        let (package, activity) = self.sdk.badging(app).await?;
        let mut caps = Map::new();
        caps.insert("appium:appPackage".into(), json!(package));
        if let Some(a) = activity {
            caps.insert("appium:appActivity".into(), json!(a));
        }
        Ok(caps)
    }

    async fn start_recording(&self, dir: &Path) -> Result<()> {
        let _ = self
            .adb
            .cmd(&["logcat", "-c"], Duration::from_secs(10))
            .await;
        let rec = self.adb.start_recording(dir.join("video.mp4")).await?;
        *self.recording.lock().await = Some(rec);
        Ok(())
    }

    async fn stop_recording(&self) -> Result<Option<PathBuf>> {
        let Some(rec) = self.recording.lock().await.take() else {
            return Ok(None);
        };
        self.adb.stop_recording(rec).await.map(Some)
    }

    async fn collect_log(&self, dir: &Path) -> Result<Option<PathBuf>> {
        let path = dir.join("device.log");
        self.adb.logcat(&path).await?;
        Ok(Some(path))
    }

    async fn reset(&self) -> Result<()> {
        if !self.emulator_alive().await {
            tracing::warn!(device = %self.id, "emulator is gone; booting again");
            return self.boot().await;
        }
        self.appium.ensure_running().await?;
        if let Err(e) = self.appium.end_all_sessions().await {
            tracing::warn!(device = %self.id, error = %e, "cannot list Appium sessions");
        }
        self.adb
            .emu(&["avd", "snapshot", "load", &self.cfg.snapshot])
            .await
            .context("loading the clean snapshot")?;
        // adb drops the device for a moment while the snapshot loads.
        tokio::time::sleep(Duration::from_secs(1)).await;
        self.adb.wait_booted(Duration::from_secs(120)).await?;
        // Prove UiAutomator2 starts before the device is offered again; a restored snapshot can
        // leave its server unable to start, which would fail the next client's session.
        if let Err(first) = self.warm_up().await {
            tracing::warn!(device = %self.id, error = %format!("{first:#}"), "UiAutomator2 did not start after reset; retrying");
            for pkg in UIA2_PACKAGES {
                let _ = self.adb.shell(&format!("am force-stop {pkg}")).await;
            }
            self.appium.end_all_sessions().await.ok();
            self.warm_up()
                .await
                .context("UiAutomator2 does not start after reset")?;
        }
        Ok(())
    }

    async fn frames(&self) -> Result<Frames> {
        self.adb.frames()
    }

    async fn shutdown(&self) {
        self.appium.stop().await;
        if let Some(mut c) = self.emulator.lock().await.take() {
            let _ = self.adb.emu(&["kill"]).await;
            let _ = tokio::time::timeout(Duration::from_secs(20), c.wait()).await;
            let _ = c.kill().await;
        }
    }
}
