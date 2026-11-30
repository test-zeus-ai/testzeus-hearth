//! The seam between the agent and a real device. Android emulators and iOS simulators implement
//! [`Device`]; tests use a fake.

use std::path::{Path, PathBuf};

use anyhow::Result;
use async_trait::async_trait;
use bytes::Bytes;
use futures::stream::BoxStream;
use serde_json::{Map, Value};

use crate::model::Platform;

/// A stream of JPEG frames for the live view.
pub type Frames = BoxStream<'static, Result<Bytes>>;

/// What the gateway sees about a device apart from its state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeviceMeta {
    pub device_name: String,
    pub os_version: String,
    pub appium_url: String,
    /// Device-owned Appium capabilities (udid, ports...).
    pub caps: Map<String, Value>,
}

#[async_trait]
pub trait Device: Send + Sync {
    fn id(&self) -> &str;
    fn pool(&self) -> &str;
    fn platform(&self) -> Platform;
    /// Current name, OS version, Appium URL and caps. Can change after a reset (new udid).
    fn meta(&self) -> DeviceMeta;

    /// Brings the device up the first time: boot, Appium, warm-up.
    async fn boot(&self) -> Result<()>;
    /// Installs an app file and returns the caps that launch it.
    async fn install_app(&self, app: &Path) -> Result<Map<String, Value>>;
    /// Starts recording the screen for a session into `dir`.
    async fn start_recording(&self, dir: &Path) -> Result<()>;
    /// Stops recording and returns the finished video, if there is one.
    async fn stop_recording(&self) -> Result<Option<PathBuf>>;
    /// Writes a device log for the session into `dir`, if that is cheap.
    async fn collect_log(&self, dir: &Path) -> Result<Option<PathBuf>>;
    /// Puts the device back into a clean state, ready for the next session.
    async fn reset(&self) -> Result<()>;
    /// Live view frames.
    async fn frames(&self) -> Result<Frames>;
    /// Stops everything the device runs (on agent exit).
    async fn shutdown(&self);
}
