//! hearth-operator: keeps each `BrowserPool` sized to demand and publishes pools, teams and API
//! keys to Redis for the gateway.
//!
//! It is one loop, run every few seconds: simple to reason about, and safe to restart at any
//! point because every decision is made from what Kubernetes and Redis say now.

mod crd;
mod pod;
mod scaling;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use hearth_core::auth::hash_key;
use hearth_core::store::{Store, now_ms};
use hearth_core::telemetry;
use k8s_openapi::api::core::v1::{Pod, Secret};
use kube::api::{Api, DeleteParams, ListParams, Patch, PatchParams, PostParams};
use kube::{Client, CustomResourceExt};

use crate::crd::{BrowserPool, EngineName, PoolStatus, Team};
use crate::pod::{POOL_LABEL, PodDefaults, browser_pod};
use crate::scaling::{Action, Limits, Observed, plan};

pub const TEAM_LABEL: &str = "hearth.dev/team";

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
    /// Browser image for pools that name none; `{version}` becomes the Playwright version.
    #[arg(
        long,
        env = "HEARTH_BROWSER_IMAGE",
        default_value = "ghcr.io/hearth-dev/hearth-browser:{version}"
    )]
    browser_image: String,
    #[arg(long, env = "HEARTH_BROWSER_PULL_POLICY")]
    browser_pull_policy: Option<String>,
    /// Secret with the browser pods' Redis and storage settings.
    #[arg(long, env = "HEARTH_NODE_ENV_SECRET", default_value = "hearth-node")]
    node_env_secret: String,
    #[arg(long, env = "HEARTH_RECONCILE_SECS", default_value_t = 3)]
    reconcile_secs: u64,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print the CustomResourceDefinitions as JSON (valid YAML) and exit.
    Crds,
}

pub fn engine_str(e: EngineName) -> &'static str {
    hearth_core::model::Engine::from(e).as_str()
}

struct Operator {
    ns: String,
    pools: Api<BrowserPool>,
    teams: Api<Team>,
    pods: Api<Pod>,
    secrets: Api<Secret>,
    store: Store,
    defaults: PodDefaults,
    /// When each pool started having more idle pods than it needs.
    over_since: HashMap<String, u64>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(Command::Crds) = cli.command {
        for crd in [BrowserPool::crd(), Team::crd()] {
            println!("---\n{}", serde_json::to_string_pretty(&crd)?);
        }
        return Ok(());
    }
    telemetry::init("hearth-operator");
    let client = Client::try_default()
        .await
        .context("cannot reach the Kubernetes API")?;
    let ns = cli.namespace.clone();
    let mut op = Operator {
        pools: Api::namespaced(client.clone(), &ns),
        teams: Api::namespaced(client.clone(), &ns),
        pods: Api::namespaced(client.clone(), &ns),
        secrets: Api::namespaced(client, &ns),
        store: Store::connect(&cli.redis_url, &cli.redis_prefix).await?,
        defaults: PodDefaults {
            image: cli.browser_image,
            env_secret: cli.node_env_secret,
            redis_prefix: cli.redis_prefix,
            image_pull_policy: cli.browser_pull_policy,
        },
        over_since: HashMap::new(),
        ns,
    };
    tracing::info!(namespace = %op.ns, "operator running");
    let mut tick = tokio::time::interval(Duration::from_secs(cli.reconcile_secs));
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if let Err(e) = op.reconcile().await {
                    tracing::error!(error = %format!("{e:#}"), "reconcile failed");
                }
            }
            _ = term.recv() => return Ok(()),
        }
    }
}

impl Operator {
    async fn reconcile(&mut self) -> Result<()> {
        self.sync_teams().await?;
        let pools = self.pools.list(&ListParams::default()).await?.items;
        let infos: Vec<_> = pools
            .iter()
            .filter_map(|p| {
                let info = p.info();
                if info.is_none() {
                    tracing::warn!(pool = %p.pool_name(), "playwrightVersion must be major.minor, e.g. 1.64");
                }
                info
            })
            .collect();
        self.store.publish_pools(&infos).await?;
        for pool in &pools {
            if let Err(e) = self.reconcile_pool(pool).await {
                tracing::error!(pool = %pool.pool_name(), error = %format!("{e:#}"), "pool reconcile failed");
            }
        }
        Ok(())
    }

    async fn reconcile_pool(&mut self, pool: &BrowserPool) -> Result<()> {
        let name = pool.pool_name();
        let selector = ListParams::default().labels(&format!("{POOL_LABEL}={name}"));
        let mut alive = HashSet::new();
        for p in self.pods.list(&selector).await?.items {
            let pod_name = p.metadata.name.clone().unwrap_or_default();
            let phase = p
                .status
                .as_ref()
                .and_then(|s| s.phase.clone())
                .unwrap_or_default();
            if phase == "Succeeded" || phase == "Failed" {
                self.store.forget_pod(&name, &pod_name).await?;
                self.delete_pod(&pod_name).await;
            } else if p.metadata.deletion_timestamp.is_none() {
                alive.insert(pod_name);
            }
        }
        // Forget registrations of pods that are gone.
        for registered in self
            .store
            .ready_pods(&name)
            .await?
            .into_iter()
            .chain(self.store.leased_pods(&name).await?)
        {
            if !alive.contains(&registered) {
                self.store.forget_pod(&name, &registered).await?;
            }
        }

        let counts = self.store.pool_counts(&name).await?;
        let obs = Observed {
            alive: alive.len() as u64,
            ready: counts.ready,
            leased: counts.leased,
            queued: counts.queued,
        };
        let limits = Limits {
            warm: pool.spec.warm as u64,
            max_sessions: pool.spec.max_sessions as u64,
            scale_down_delay_ms: pool.spec.scale_down_delay_seconds * 1000,
        };
        let (action, over) = plan(limits, obs, self.over_since.get(&name).copied(), now_ms());
        match over {
            Some(t) => self.over_since.insert(name.clone(), t),
            None => self.over_since.remove(&name),
        };
        match action {
            Action::Create(n) => self.create_pods(pool, n).await?,
            Action::Retire(n) => self.retire_pods(&name, n).await?,
            Action::Hold => {}
        }
        self.write_status(pool, obs).await
    }

    async fn create_pods(&self, pool: &BrowserPool, n: u64) -> Result<()> {
        let template = browser_pod(pool, &self.defaults);
        for _ in 0..n {
            self.pods.create(&PostParams::default(), &template).await?;
        }
        tracing::info!(pool = %pool.pool_name(), created = n, "added browser pods");
        Ok(())
    }

    /// Removes idle pods. Each is first taken out of the ready set atomically, so a pod a client
    /// is claiming at the same moment is never deleted.
    async fn retire_pods(&self, pool: &str, n: u64) -> Result<()> {
        let mut retired = 0;
        for pod_name in self.store.ready_pods(pool).await? {
            if retired == n {
                break;
            }
            if self.store.retire_ready(pool, &pod_name).await? {
                self.delete_pod(&pod_name).await;
                retired += 1;
            }
        }
        tracing::info!(pool, retired, "removed idle browser pods");
        Ok(())
    }

    async fn delete_pod(&self, name: &str) {
        if let Err(e) = self.pods.delete(name, &DeleteParams::default()).await {
            tracing::debug!(pod = name, error = %e, "pod delete failed");
        }
    }

    async fn write_status(&self, pool: &BrowserPool, obs: Observed) -> Result<()> {
        let status = PoolStatus {
            ready: obs.ready,
            busy: obs.leased,
            starting: obs.starting(),
            queued: obs.queued,
            message: None,
        };
        if pool.status.as_ref() == Some(&status) {
            return Ok(());
        }
        let patch = serde_json::json!({ "status": status });
        self.pools
            .patch_status(
                &pool.pool_name(),
                &PatchParams::default(),
                &Patch::Merge(&patch),
            )
            .await?;
        Ok(())
    }

    /// Publishes team limits and the API key table.
    async fn sync_teams(&self) -> Result<()> {
        for team in self.teams.list(&ListParams::default()).await?.items {
            let name = team.metadata.name.clone().unwrap_or_default();
            self.store
                .set_team_limit(&name, team.spec.max_sessions)
                .await?;
        }
        let secrets = self
            .secrets
            .list(&ListParams::default().labels(TEAM_LABEL))
            .await?
            .items;
        let mut keys = HashMap::new();
        for s in secrets {
            let team = s
                .metadata
                .labels
                .as_ref()
                .and_then(|l| l.get(TEAM_LABEL))
                .cloned();
            let key = s
                .data
                .as_ref()
                .and_then(|d| d.get("key"))
                .map(|b| String::from_utf8_lossy(&b.0).into_owned());
            if let (Some(team), Some(key)) = (team, key) {
                keys.insert(hash_key(&key), team);
            }
        }
        self.store.replace_api_keys(&keys).await
    }
}
