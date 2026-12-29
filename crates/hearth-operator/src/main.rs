//! hearth-operator: keeps each `BrowserPool` (and each in-cluster `DevicePool`) sized to demand,
//! and publishes pools, teams, API keys and agent tokens to Redis for the gateway.
//!
//! It is one loop, run every few seconds, and for a browser pool also as soon as its demand grows:
//! simple to reason about, and safe to restart at any point because every decision is made from
//! what Kubernetes and Redis say now.

mod crd;
mod emulator;
mod pod;
mod reconcile;
mod scaling;
mod sync;

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use hearth_core::store::Store;
use hearth_core::telemetry;
use k8s_openapi::api::core::v1::{Pod, Secret};
use kube::api::Api;
use kube::{Client, CustomResourceExt};

use crate::crd::{BrowserPool, DevicePool, EngineName, Team};
use crate::pod::PodDefaults;
use crate::scaling::Demand;

pub const TEAM_LABEL: &str = "hearth.testzeus.com/team";
pub const AGENT_LABEL: &str = "hearth.testzeus.com/agent";

#[derive(Debug, Parser)]
#[command(name = "hearth-operator", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[arg(long, env = "HEARTH_NAMESPACE", default_value = "hearth")]
    namespace: String,
    #[arg(long, env = "HEARTH_REDIS_URL", default_value = "")]
    redis_url: String,
    #[arg(long, env = "HEARTH_REDIS_PREFIX", default_value = "hearth")]
    redis_prefix: String,
    /// Browser image for Playwright pools that name none; `{version}` becomes the version.
    #[arg(
        long,
        env = "HEARTH_BROWSER_IMAGE",
        default_value = "ghcr.io/test-zeus-ai/hearth-browser:{version}"
    )]
    browser_image: String,
    /// Browser image for WebDriver pools that name none.
    #[arg(
        long,
        env = "HEARTH_WEBDRIVER_IMAGE",
        default_value = "ghcr.io/test-zeus-ai/hearth-browser-webdriver:latest"
    )]
    webdriver_image: String,
    /// Image for in-cluster Android emulators.
    #[arg(
        long,
        env = "HEARTH_ANDROID_IMAGE",
        default_value = "ghcr.io/test-zeus-ai/hearth-android:35"
    )]
    android_image: String,
    #[arg(long, env = "HEARTH_BROWSER_PULL_POLICY")]
    browser_pull_policy: Option<String>,
    /// Secret with the browser pods' Redis and storage settings.
    #[arg(long, env = "HEARTH_NODE_ENV_SECRET", default_value = "hearth-node")]
    node_env_secret: String,
    /// Where in-cluster agents reach the gateway.
    #[arg(
        long,
        env = "HEARTH_GATEWAY_URL",
        default_value = "http://hearth-gateway"
    )]
    gateway_url: String,
    /// Secret holding the in-cluster agent token.
    #[arg(
        long,
        env = "HEARTH_AGENT_SECRET",
        default_value = "hearth-agent-cluster"
    )]
    agent_secret: String,
    #[arg(long, env = "HEARTH_RECONCILE_SECS", default_value_t = 3)]
    reconcile_secs: u64,
    /// How often to look for new demand between passes, at least 50; 0 waits for the next pass.
    #[arg(long, env = "HEARTH_REACT_MS", default_value_t = 200)]
    react_ms: u64,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print the CustomResourceDefinitions as JSON (valid YAML) and exit.
    Crds,
}

pub fn engine_str(e: EngineName) -> &'static str {
    hearth_core::model::Engine::from(e).as_str()
}

pub struct Operator {
    pub ns: String,
    pub pools: Api<BrowserPool>,
    pub device_pools: Api<DevicePool>,
    pub teams: Api<Team>,
    pub pods: Api<Pod>,
    pub secrets: Api<Secret>,
    pub store: Store,
    pub defaults: PodDefaults,
    /// When each pool started having more idle pods than it needs.
    pub over_since: HashMap<String, u64>,
    /// The browser pools of the last full pass.
    pub known: Vec<BrowserPool>,
    /// Each browser pool's demand when it was last looked at.
    pub seen: HashMap<String, Demand>,
    /// How many pods each browser pool may still get before the next full pass.
    pub left: HashMap<String, u64>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(Command::Crds) = cli.command {
        for crd in [BrowserPool::crd(), DevicePool::crd(), Team::crd()] {
            println!("---\n{}", serde_json::to_string_pretty(&crd)?);
        }
        return Ok(());
    }
    telemetry::init("hearth-operator");
    let client = Client::try_default()
        .await
        .context("cannot reach the Kubernetes API")?;
    let ns = cli.namespace.clone();
    let store = Store::connect(&cli.redis_url, &cli.redis_prefix).await?;
    // Pods carry the farm id, so it must be settled before the first pod template.
    match store.farm_id().await {
        Ok(id) => telemetry::set_farm_id(&id),
        Err(e) => tracing::warn!(error = %e, "no farm id for telemetry"),
    }
    let telemetry_env = pod::telemetry_env(&telemetry::settings(), telemetry::farm_id());
    let mut op = Operator {
        pools: Api::namespaced(client.clone(), &ns),
        device_pools: Api::namespaced(client.clone(), &ns),
        teams: Api::namespaced(client.clone(), &ns),
        pods: Api::namespaced(client.clone(), &ns),
        secrets: Api::namespaced(client, &ns),
        store,
        defaults: PodDefaults {
            image: cli.browser_image,
            webdriver_image: cli.webdriver_image,
            android_image: cli.android_image,
            gateway_url: cli.gateway_url,
            agent_secret: cli.agent_secret,
            env_secret: cli.node_env_secret,
            redis_prefix: cli.redis_prefix,
            image_pull_policy: cli.browser_pull_policy,
            telemetry_env,
        },
        over_since: HashMap::new(),
        known: Vec::new(),
        seen: HashMap::new(),
        left: HashMap::new(),
        ns,
    };
    tracing::info!(namespace = %op.ns, "operator running");
    let mut tick = tokio::time::interval(Duration::from_secs(cli.reconcile_secs));
    let mut react = tokio::time::interval(Duration::from_millis(cli.react_ms.max(50)));
    react.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    // Looking early waits for a full pass that worked, so an outage is logged once per pass.
    let mut healthy = false;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let done = op.reconcile().await;
                healthy = done.is_ok();
                if let Err(e) = done {
                    tracing::error!(error = %format!("{e:#}"), "reconcile failed");
                }
            }
            _ = react.tick(), if cli.react_ms > 0 && healthy => {
                if let Err(e) = op.reconcile_browser_pools(false).await {
                    healthy = false;
                    tracing::warn!(error = %format!("{e:#}"), "could not look for new demand");
                }
            }
            _ = term.recv() => {
                telemetry::shutdown();
                return Ok(());
            }
        }
    }
}
