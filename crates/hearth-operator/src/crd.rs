//! Hearth's custom resources.

use std::collections::BTreeMap;

use hearth_core::devices::DevicePoolInfo;
use hearth_core::model::{Engine, MinorVersion, PoolInfo, Protocol};
use kube::CustomResource;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A set of identical browsers. One pod serves one session; idle pods wait warm.
#[derive(CustomResource, Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[kube(
    group = "hearth.testzeus.com",
    version = "v1alpha1",
    kind = "BrowserPool",
    namespaced,
    status = "PoolStatus",
    shortname = "bpool",
    printcolumn = r#"{"name":"Engine","type":"string","jsonPath":".spec.engine"}"#,
    printcolumn = r#"{"name":"Protocol","type":"string","jsonPath":".spec.protocol"}"#,
    printcolumn = r#"{"name":"Playwright","type":"string","jsonPath":".spec.playwrightVersion"}"#,
    printcolumn = r#"{"name":"Ready","type":"integer","jsonPath":".status.ready"}"#,
    printcolumn = r#"{"name":"Busy","type":"integer","jsonPath":".status.busy"}"#,
    printcolumn = r#"{"name":"Queued","type":"integer","jsonPath":".status.queued"}"#
)]
#[serde(rename_all = "camelCase")]
pub struct BrowserPoolSpec {
    /// chromium, firefox or webkit.
    pub engine: EngineName,
    /// `playwright` (Playwright and CDP clients) or `webdriver` (Selenium; chromium and firefox).
    #[serde(default)]
    pub protocol: ProtocolName,
    /// Playwright `major.minor` the pool runs; clients must use the same. Ignored for `webdriver`.
    #[serde(default)]
    pub playwright_version: String,
    /// Browser image. Defaults to the operator's image for this Playwright version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Idle pods kept ready for new sessions.
    #[serde(default = "default_warm")]
    pub warm: u32,
    /// Idle pods kept for every 100 busy ones, when that is more than `warm`: the next sessions of
    /// a test run find a browser waiting, and an idle farm keeps none. 0 turns it off.
    #[serde(default)]
    #[schemars(range(max = 200))]
    pub warm_busy_percent: u32,
    /// Most sessions the pool runs at once.
    #[serde(default = "default_max_sessions")]
    pub max_sessions: u32,
    /// How long a session request may wait for a browser.
    #[serde(default = "default_queue_timeout")]
    pub queue_timeout_seconds: u64,
    /// Longest a session may run.
    #[serde(default = "default_max_session")]
    pub max_session_seconds: u64,
    /// Idle pods above `warm` are removed after this long.
    #[serde(default = "default_scale_down_delay")]
    pub scale_down_delay_seconds: u64,
    #[serde(default)]
    pub resources: PodResources,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub node_selector: BTreeMap<String, String>,
    /// Taints the browser pods may run beside, for nodes reserved for browsers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 32))]
    pub tolerations: Vec<PodToleration>,
}

/// A Kubernetes pod toleration. A type of its own rather than `k8s_openapi`'s, so that the CRD can
/// carry the API server's rules for a pod: a pool with a toleration that no pod may have would lose
/// its idle pods and never get new ones. The rules across fields are below; the ones for the text
/// of `key` and `value` are on the fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(extend("x-kubernetes-validations" = [
    {
        "rule": "!has(self.value) || self.value == '' || !has(self.operator) || self.operator != 'Exists'",
        "message": "operator Exists takes no value"
    },
    {
        "rule": "(has(self.key) && self.key != '') || (has(self.operator) && self.operator == 'Exists')",
        "message": "a toleration without a key needs operator Exists"
    },
    {
        "rule": "!has(self.tolerationSeconds) || (has(self.effect) && self.effect == 'NoExecute')",
        "message": "tolerationSeconds needs effect NoExecute"
    },
    {
        "rule": "!has(self.key) || self.key.indexOf('/') <= 253",
        "message": "the part of a key before the slash is at most 253 characters"
    }
]))]
pub struct PodToleration {
    /// The taint's key. Empty, with `operator: Exists`, matches every taint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(
        length(max = 317),
        regex(
            pattern = r"^(([a-z0-9]([-a-z0-9]*[a-z0-9])?(\.[a-z0-9]([-a-z0-9]*[a-z0-9])?)*/)?[A-Za-z0-9]([-A-Za-z0-9_.]{0,61}[A-Za-z0-9])?)?$"
        )
    )]
    pub key: Option<String>,
    /// `Equal` (the default) compares `value`; `Exists` matches any value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<TolerationOperator>,
    /// The taint's value, with `operator: Equal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(
        length(max = 63),
        regex(pattern = r"^([A-Za-z0-9]([-A-Za-z0-9_.]{0,61}[A-Za-z0-9])?)?$")
    )]
    pub value: Option<String>,
    /// The taint's effect. Empty matches every effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<TaintEffect>,
    /// With `effect: NoExecute`, how long a pod stays on a node that gets the taint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toleration_seconds: Option<i64>,
}

/// How a toleration compares with a taint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub enum TolerationOperator {
    Equal,
    Exists,
}

impl TolerationOperator {
    /// The word a pod spec uses.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Equal => "Equal",
            Self::Exists => "Exists",
        }
    }
}

/// What a taint does to a pod that does not tolerate it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub enum TaintEffect {
    NoSchedule,
    PreferNoSchedule,
    NoExecute,
}

impl TaintEffect {
    /// The word a pod spec uses.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoSchedule => "NoSchedule",
            Self::PreferNoSchedule => "PreferNoSchedule",
            Self::NoExecute => "NoExecute",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EngineName {
    Chromium,
    Firefox,
    Webkit,
}

impl From<EngineName> for Engine {
    fn from(e: EngineName) -> Self {
        match e {
            EngineName::Chromium => Engine::Chromium,
            EngineName::Firefox => Engine::Firefox,
            EngineName::Webkit => Engine::Webkit,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProtocolName {
    #[default]
    Playwright,
    Webdriver,
}

impl From<ProtocolName> for Protocol {
    fn from(p: ProtocolName) -> Self {
        match p {
            ProtocolName::Playwright => Protocol::Playwright,
            ProtocolName::Webdriver => Protocol::Webdriver,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PodResources {
    #[serde(default = "default_cpu")]
    pub cpu: String,
    #[serde(default = "default_memory")]
    pub memory: String,
    /// Size of `/dev/shm`; browsers crash on big pages without it.
    #[serde(default = "default_shm")]
    pub shm: String,
}

impl Default for PodResources {
    fn default() -> Self {
        Self {
            cpu: default_cpu(),
            memory: default_memory(),
            shm: default_shm(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PoolStatus {
    pub ready: u64,
    pub busy: u64,
    pub starting: u64,
    pub queued: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// A team: who may use the farm and how much. API keys are Secrets labelled
/// `hearth.testzeus.com/team: <name>` with the key in `data.key`.
#[derive(CustomResource, Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[kube(
    group = "hearth.testzeus.com",
    version = "v1alpha1",
    kind = "Team",
    namespaced
)]
#[serde(rename_all = "camelCase")]
pub struct TeamSpec {
    /// Most sessions the team runs at once; 0 means no limit.
    #[serde(default)]
    pub max_sessions: u32,
    /// Admin teams manage the farm's hosts (the Macs and machines that run devices).
    #[serde(default)]
    pub admin: bool,
}

/// Queue timeouts are capped; the gateway fails requests left waiting much longer than this.
pub const MAX_QUEUE_TIMEOUT_SECS: u64 = 900;

fn default_warm() -> u32 {
    1
}
fn default_max_sessions() -> u32 {
    50
}
fn default_queue_timeout() -> u64 {
    120
}
fn default_max_session() -> u64 {
    3600
}
fn default_scale_down_delay() -> u64 {
    300
}
fn default_cpu() -> String {
    "1".into()
}
fn default_memory() -> String {
    "2Gi".into()
}
fn default_shm() -> String {
    "1Gi".into()
}

impl BrowserPool {
    pub fn pool_name(&self) -> String {
        self.metadata.name.clone().unwrap_or_default()
    }

    /// What the gateway needs; `None` if the pool is misconfigured.
    pub fn info(&self) -> Option<PoolInfo> {
        let protocol: Protocol = self.spec.protocol.into();
        let playwright_version = match protocol {
            Protocol::Playwright => Some(MinorVersion::parse(&self.spec.playwright_version)?),
            Protocol::Webdriver => {
                if self.spec.engine == EngineName::Webkit {
                    return None;
                }
                None
            }
        };
        Some(PoolInfo {
            name: self.pool_name(),
            engine: self.spec.engine.into(),
            protocol,
            playwright_version,
            max_sessions: self.spec.max_sessions,
            // Waiting longer than this is treated as abandoned.
            queue_timeout_secs: self.spec.queue_timeout_seconds.min(MAX_QUEUE_TIMEOUT_SECS),
        })
    }
}

/// A set of identical mobile devices. Devices come from agents on hosts (Macs for iOS, any
/// machine with the Android emulator), or, for Android, from emulator pods the operator runs
/// when `cluster` is set.
#[derive(CustomResource, Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[kube(
    group = "hearth.testzeus.com",
    version = "v1alpha1",
    kind = "DevicePool",
    namespaced,
    status = "PoolStatus",
    shortname = "dpool",
    printcolumn = r#"{"name":"Platform","type":"string","jsonPath":".spec.platform"}"#,
    printcolumn = r#"{"name":"Device","type":"string","jsonPath":".spec.deviceName"}"#,
    printcolumn = r#"{"name":"OS","type":"string","jsonPath":".spec.osVersion"}"#,
    printcolumn = r#"{"name":"Ready","type":"integer","jsonPath":".status.ready"}"#,
    printcolumn = r#"{"name":"Busy","type":"integer","jsonPath":".status.busy"}"#,
    printcolumn = r#"{"name":"Queued","type":"integer","jsonPath":".status.queued"}"#
)]
#[serde(rename_all = "camelCase")]
pub struct DevicePoolSpec {
    /// android or ios.
    pub platform: PlatformName,
    /// Shown to users and matched against `appium:deviceName`.
    #[serde(default)]
    pub device_name: String,
    /// Matched against `appium:platformVersion`.
    #[serde(default)]
    pub os_version: String,
    #[serde(default = "default_device_max")]
    pub max_sessions: u32,
    #[serde(default = "default_device_queue_timeout")]
    pub queue_timeout_seconds: u64,
    /// A session with no command for this long is ended.
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_seconds: u64,
    /// Android only: run emulators as pods in this cluster (needs nodes with /dev/kvm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster: Option<ClusterEmulators>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PlatformName {
    Android,
    Ios,
}

impl PlatformName {
    pub fn as_str(self) -> &'static str {
        match self {
            PlatformName::Android => "android",
            PlatformName::Ios => "ios",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClusterEmulators {
    /// Emulator image (system image, Appium and hearth-agent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Idle emulators kept booted.
    #[serde(default = "default_warm")]
    pub warm: u32,
    #[serde(default = "default_emulator_resources")]
    pub resources: PodResources,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub node_selector: BTreeMap<String, String>,
    /// Idle emulators above `warm` are removed after this long.
    #[serde(default = "default_scale_down_delay")]
    pub scale_down_delay_seconds: u64,
}

fn default_device_max() -> u32 {
    10
}
fn default_device_queue_timeout() -> u64 {
    300
}
fn default_idle_timeout() -> u64 {
    300
}
fn default_emulator_resources() -> PodResources {
    PodResources {
        cpu: "4".into(),
        memory: "6Gi".into(),
        shm: "512Mi".into(),
    }
}

impl DevicePool {
    pub fn pool_name(&self) -> String {
        self.metadata.name.clone().unwrap_or_default()
    }

    pub fn info(&self) -> DevicePoolInfo {
        DevicePoolInfo {
            name: self.pool_name(),
            platform: self.spec.platform.as_str().into(),
            device_name: self.spec.device_name.clone(),
            os_version: self.spec.os_version.clone(),
            max_sessions: self.spec.max_sessions,
            queue_timeout_secs: self.spec.queue_timeout_seconds.min(MAX_QUEUE_TIMEOUT_SECS),
            idle_timeout_secs: self.spec.idle_timeout_seconds,
        }
    }
}
