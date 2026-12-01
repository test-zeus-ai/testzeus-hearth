//! The agent's configuration file (TOML) and the port plan derived from it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::model::Platform;

/// The whole configuration file. See the crate README for a commented example.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Base URL of the gateway, e.g. `https://hearth.example.com`.
    pub gateway_url: String,
    /// The agent token. Prefer `agent_token_file` or `HEARTH_AGENT_TOKEN`.
    #[serde(default)]
    pub agent_token: Option<String>,
    #[serde(default)]
    pub agent_token_file: Option<PathBuf>,
    /// Unique host name; every device id starts with `<host>-`.
    pub host: String,
    /// The URL the gateway uses to reach this agent.
    pub agent_url: String,
    /// Address the agent listens on.
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Scratch space: app cache, recordings, unpacked apps.
    #[serde(default = "default_work_dir")]
    pub work_dir: PathBuf,
    #[serde(default = "default_heartbeat")]
    pub heartbeat_secs: u64,
    /// How many uploaded apps to keep on disk.
    #[serde(default = "default_app_cache")]
    pub app_cache_entries: usize,
    #[serde(default)]
    pub appium: AppiumConfig,
    #[serde(default)]
    pub ports: PortBases,
    #[serde(default)]
    pub android: AndroidConfig,
    #[serde(default)]
    pub ios: IosConfig,
    #[serde(default)]
    pub devices: Vec<DeviceGroup>,
    /// The farm decides which devices run here (set by `hearth-agent join`); `devices` stays
    /// empty.
    #[serde(default)]
    pub managed: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AppiumConfig {
    /// The `appium` executable.
    pub bin: String,
    /// Extra arguments for every Appium server.
    pub args: Vec<String>,
}

impl Default for AppiumConfig {
    fn default() -> Self {
        Self {
            bin: "appium".into(),
            args: Vec::new(),
        }
    }
}

/// First port of each range; device `i` (counting all devices from 0) gets `base + i`.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct PortBases {
    pub appium: u16,
    pub wda: u16,
    pub mjpeg: u16,
    pub android_system: u16,
    /// Emulator console ports go up in steps of two (the adb port is the next one).
    pub emulator_console: u16,
}

impl Default for PortBases {
    fn default() -> Self {
        Self {
            appium: 4723,
            wda: 8100,
            mjpeg: 9100,
            android_system: 8200,
            emulator_console: 5554,
        }
    }
}

/// Ports one device uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevicePorts {
    pub appium: u16,
    pub wda: u16,
    pub mjpeg: u16,
    pub android_system: u16,
    pub emulator_console: u16,
}

impl PortBases {
    pub fn for_index(&self, i: u16) -> DevicePorts {
        DevicePorts {
            appium: self.appium + i,
            wda: self.wda + i,
            mjpeg: self.mjpeg + i,
            android_system: self.android_system + i,
            emulator_console: self.emulator_console + 2 * i,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AndroidConfig {
    /// Android SDK root; `ANDROID_HOME`/`ANDROID_SDK_ROOT` when empty.
    pub sdk_root: Option<PathBuf>,
    /// Name of the clean Quick Boot snapshot.
    pub snapshot: String,
    /// Show the emulator window (handy on a desktop host).
    pub window: bool,
    /// Extra emulator arguments, e.g. `["-gpu", "swiftshader_indirect"]`.
    pub emulator_args: Vec<String>,
    pub boot_timeout_secs: u64,
}

impl Default for AndroidConfig {
    fn default() -> Self {
        Self {
            sdk_root: None,
            snapshot: "hearth-clean".into(),
            window: false,
            emulator_args: Vec::new(),
            boot_timeout_secs: 300,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct IosConfig {
    /// DerivedData folder of a prebuilt WebDriverAgent; enables `usePrebuiltWDA`.
    pub wda_derived_data: Option<PathBuf>,
    /// How long a new golden runs before it is shut down, so first-boot work settles.
    pub golden_settle_secs: u64,
    pub boot_timeout_secs: u64,
    /// How long to wait for WebDriverAgent during warm-up.
    pub wda_launch_timeout_secs: u64,
}

impl Default for IosConfig {
    fn default() -> Self {
        Self {
            wda_derived_data: None,
            golden_settle_secs: 30,
            boot_timeout_secs: 240,
            wda_launch_timeout_secs: 240,
        }
    }
}

/// A group of identical devices.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct DeviceGroup {
    pub pool: String,
    pub platform: Platform,
    /// Android: the AVD to run.
    #[serde(default)]
    pub avd: Option<String>,
    /// iOS: device type name or identifier, e.g. `iPhone 17`.
    #[serde(default)]
    pub device_type: Option<String>,
    /// iOS: runtime name or identifier, e.g. `iOS 27.2`.
    #[serde(default)]
    pub runtime: Option<String>,
    #[serde(default = "one")]
    pub count: u16,
    /// iOS: `portrait` or `landscape`; iPads default to landscape.
    #[serde(default)]
    pub orientation: Option<Orientation>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    Portrait,
    Landscape,
}

impl DeviceGroup {
    /// The orientation a device of this group starts in.
    pub fn orientation(&self) -> Orientation {
        self.orientation.unwrap_or_else(|| {
            let is_ipad = self
                .device_type
                .as_deref()
                .is_some_and(|t| t.to_ascii_lowercase().contains("ipad"));
            if is_ipad {
                Orientation::Landscape
            } else {
                Orientation::Portrait
            }
        })
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let cfg: Config =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<()> {
        if self.host.is_empty() || !self.host.chars().all(id_char) {
            bail!("host must be non-empty and use only letters, digits, `-` and `_`");
        }
        if !self.gateway_url.starts_with("http") || !self.agent_url.starts_with("http") {
            bail!("gateway_url and agent_url must be http(s) URLs");
        }
        if self.managed && !self.devices.is_empty() {
            bail!(
                "this host's devices are chosen in the farm (managed = true); remove the [[devices]] entries"
            );
        }
        for g in &self.devices {
            if g.pool.is_empty() || !g.pool.chars().all(id_char) {
                bail!("pool `{}`: use only letters, digits, `-` and `_`", g.pool);
            }
            if g.count == 0 {
                bail!("pool `{}`: count must be at least 1", g.pool);
            }
            match g.platform {
                Platform::Android if g.avd.is_none() => {
                    bail!("pool `{}`: android devices need `avd`", g.pool)
                }
                Platform::Ios if g.device_type.is_none() || g.runtime.is_none() => {
                    bail!(
                        "pool `{}`: ios devices need `device_type` and `runtime`",
                        g.pool
                    )
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The agent token, from the config, a file or `HEARTH_AGENT_TOKEN`, in that order.
    pub fn token(&self) -> Result<String> {
        if let Some(t) = self.agent_token.as_ref().filter(|t| !t.is_empty()) {
            return Ok(t.clone());
        }
        if let Some(path) = &self.agent_token_file {
            let t = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            return Ok(t.trim().to_string());
        }
        std::env::var("HEARTH_AGENT_TOKEN")
            .ok()
            .filter(|t| !t.is_empty())
            .context("no agent token: set agent_token, agent_token_file or HEARTH_AGENT_TOKEN")
    }

    /// Every device the config describes, with its id and ports.
    pub fn plan(&self) -> Vec<PlannedDevice> {
        let mut out = Vec::new();
        for g in &self.devices {
            for n in 1..=g.count {
                let index = out.len() as u16;
                out.push(PlannedDevice {
                    id: format!("{}-{}-{n}", self.host, g.pool),
                    group: g.clone(),
                    ports: self.ports.for_index(index),
                });
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedDevice {
    pub id: String,
    pub group: DeviceGroup,
    pub ports: DevicePorts,
}

fn id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

fn default_listen() -> String {
    "0.0.0.0:4800".into()
}
fn default_work_dir() -> PathBuf {
    std::env::temp_dir().join("hearth-agent")
}
fn default_heartbeat() -> u64 {
    3
}
fn default_app_cache() -> usize {
    8
}
fn one() -> u16 {
    1
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
