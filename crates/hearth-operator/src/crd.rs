//! Hearth's custom resources.

use std::collections::BTreeMap;

use hearth_core::model::{Engine, MinorVersion, PoolInfo};
use kube::CustomResource;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A set of identical browsers. One pod serves one session; idle pods wait warm.
#[derive(CustomResource, Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[kube(
    group = "hearth.dev",
    version = "v1alpha1",
    kind = "BrowserPool",
    namespaced,
    status = "PoolStatus",
    shortname = "bpool",
    printcolumn = r#"{"name":"Engine","type":"string","jsonPath":".spec.engine"}"#,
    printcolumn = r#"{"name":"Playwright","type":"string","jsonPath":".spec.playwrightVersion"}"#,
    printcolumn = r#"{"name":"Ready","type":"integer","jsonPath":".status.ready"}"#,
    printcolumn = r#"{"name":"Busy","type":"integer","jsonPath":".status.busy"}"#,
    printcolumn = r#"{"name":"Queued","type":"integer","jsonPath":".status.queued"}"#
)]
#[serde(rename_all = "camelCase")]
pub struct BrowserPoolSpec {
    /// chromium, firefox or webkit.
    pub engine: EngineName,
    /// Playwright `major.minor` the pool runs. Clients must use the same.
    pub playwright_version: String,
    /// Browser image. Defaults to the operator's image for this Playwright version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Idle pods kept ready for new sessions.
    #[serde(default = "default_warm")]
    pub warm: u32,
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
/// `hearth.dev/team: <name>` with the key in `data.key`.
#[derive(CustomResource, Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[kube(group = "hearth.dev", version = "v1alpha1", kind = "Team", namespaced)]
#[serde(rename_all = "camelCase")]
pub struct TeamSpec {
    /// Most sessions the team runs at once; 0 means no limit.
    #[serde(default)]
    pub max_sessions: u32,
}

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

    /// What the gateway needs; `None` if the version is not `major.minor`.
    pub fn info(&self) -> Option<PoolInfo> {
        Some(PoolInfo {
            name: self.pool_name(),
            engine: self.spec.engine.into(),
            playwright_version: MinorVersion::parse(&self.spec.playwright_version)?,
            max_sessions: self.spec.max_sessions,
            queue_timeout_secs: self.spec.queue_timeout_seconds,
        })
    }
}
