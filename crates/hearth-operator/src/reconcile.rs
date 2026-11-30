//! Sizing pools of pods to demand. Browser pools and in-cluster emulator pools share the logic;
//! they differ in the pod they create and how a pod's name maps to what it registers as.

use std::collections::HashSet;

use anyhow::Result;
use hearth_core::store::now_ms;
use k8s_openapi::api::core::v1::Pod;
use kube::api::{DeleteParams, ListParams, Patch, PatchParams, PostParams};

use crate::Operator;
use crate::crd::{BrowserPool, DevicePool, PoolStatus};
use crate::emulator::{device_id, emulator_pod};
use crate::pod::{POOL_LABEL, browser_pod};
use crate::scaling::{Action, Limits, Observed, plan};

/// One group of pods the operator sizes.
pub struct Group<'a> {
    pub name: String,
    pub template: Pod,
    pub limits: Limits,
    /// What a pod registers as in Redis (browser pods: their name; emulators: a device id).
    pub registered_as: &'a dyn Fn(&str) -> String,
}

impl Operator {
    pub async fn reconcile(&mut self) -> Result<()> {
        self.sync_teams_and_tokens().await?;
        let pools = self.pools.list(&ListParams::default()).await?.items;
        let infos: Vec<_> = pools
            .iter()
            .filter_map(|p| {
                let info = p.info();
                if info.is_none() {
                    tracing::warn!(pool = %p.pool_name(), "invalid pool: playwright pools need playwrightVersion major.minor; webdriver pools support chromium and firefox");
                }
                info
            })
            .collect();
        self.store.publish_pools(&infos).await?;
        for pool in &pools {
            if let Err(e) = self.reconcile_browser_pool(pool).await {
                tracing::error!(pool = %pool.pool_name(), error = %format!("{e:#}"), "pool reconcile failed");
            }
        }
        let device_pools = self.device_pools.list(&ListParams::default()).await?.items;
        self.store
            .publish_device_pools(
                &device_pools
                    .iter()
                    .map(DevicePool::info)
                    .collect::<Vec<_>>(),
            )
            .await?;
        for pool in &device_pools {
            if let Err(e) = self.reconcile_device_pool(pool).await {
                tracing::error!(pool = %pool.pool_name(), error = %format!("{e:#}"), "device pool reconcile failed");
            }
        }
        Ok(())
    }

    async fn reconcile_browser_pool(&mut self, pool: &BrowserPool) -> Result<()> {
        let s = &pool.spec;
        let same = |n: &str| n.to_string();
        let group = Group {
            name: pool.pool_name(),
            template: browser_pod(pool, &self.defaults),
            limits: Limits {
                warm: s.warm as u64,
                max_sessions: s.max_sessions as u64,
                scale_down_delay_ms: s.scale_down_delay_seconds * 1000,
            },
            registered_as: &same,
        };
        let obs = self.reconcile_group(&group).await?;
        let status = status_of(obs);
        if pool.status.as_ref() != Some(&status) {
            let patch = serde_json::json!({ "status": status });
            self.pools
                .patch_status(&group.name, &PatchParams::default(), &Patch::Merge(&patch))
                .await?;
        }
        Ok(())
    }

    async fn reconcile_device_pool(&mut self, pool: &DevicePool) -> Result<()> {
        let name = pool.pool_name();
        let obs = match &pool.spec.cluster {
            Some(cluster) => {
                let group = Group {
                    name: name.clone(),
                    template: emulator_pod(pool, cluster, &self.defaults),
                    limits: Limits {
                        warm: cluster.warm as u64,
                        max_sessions: pool.spec.max_sessions as u64,
                        scale_down_delay_ms: cluster.scale_down_delay_seconds * 1000,
                    },
                    registered_as: &device_id,
                };
                self.reconcile_group(&group).await?
            }
            // Devices on hosts: nothing to create, just report.
            None => {
                let c = self.store.pool_counts(&name).await?;
                Observed {
                    alive: c.ready + c.leased,
                    ready: c.ready,
                    leased: c.leased,
                    queued: c.queued,
                }
            }
        };
        let status = status_of(obs);
        if pool.status.as_ref() != Some(&status) {
            let patch = serde_json::json!({ "status": status });
            self.device_pools
                .patch_status(&name, &PatchParams::default(), &Patch::Merge(&patch))
                .await?;
        }
        Ok(())
    }

    /// Cleans up finished pods, forgets registrations of gone pods, and creates or retires pods.
    pub async fn reconcile_group(&mut self, g: &Group<'_>) -> Result<Observed> {
        let selector = ListParams::default().labels(&format!("{POOL_LABEL}={}", g.name));
        let hash = template_hash(&g.template);
        let mut alive = HashSet::new();
        for p in self.pods.list(&selector).await?.items {
            let pod_name = p.metadata.name.clone().unwrap_or_default();
            let registered = (g.registered_as)(&pod_name);
            let phase = p
                .status
                .as_ref()
                .and_then(|s| s.phase.clone())
                .unwrap_or_default();
            let stale = p
                .metadata
                .labels
                .as_ref()
                .and_then(|l| l.get(TEMPLATE_LABEL))
                != Some(&hash);
            if phase == "Succeeded" || phase == "Failed" {
                self.store.forget_pod(&g.name, &registered).await?;
                self.delete_pod(&pod_name).await;
            } else if p.metadata.deletion_timestamp.is_some() {
                continue;
            } else if stale && self.store.retire_ready(&g.name, &registered).await? {
                // An idle pod from an older template (an upgrade): replace it. Busy ones finish first.
                tracing::info!(pool = %g.name, pod = %pod_name, "replacing an out-of-date idle pod");
                self.delete_pod(&pod_name).await;
            } else {
                alive.insert(registered);
            }
        }
        let registered = self
            .store
            .ready_pods(&g.name)
            .await?
            .into_iter()
            .chain(self.store.leased_pods(&g.name).await?);
        for r in registered {
            if !alive.contains(&r) {
                self.store.forget_pod(&g.name, &r).await?;
            }
        }
        let c = self.store.pool_counts(&g.name).await?;
        let obs = Observed {
            alive: alive.len() as u64,
            ready: c.ready,
            leased: c.leased,
            queued: c.queued,
        };
        let (action, over) = plan(
            g.limits,
            obs,
            self.over_since.get(&g.name).copied(),
            now_ms(),
        );
        match over {
            Some(t) => self.over_since.insert(g.name.clone(), t),
            None => self.over_since.remove(&g.name),
        };
        match action {
            Action::Create(n) => {
                let mut pod = g.template.clone();
                pod.metadata
                    .labels
                    .get_or_insert_with(Default::default)
                    .insert(TEMPLATE_LABEL.into(), hash.clone());
                for _ in 0..n {
                    self.pods.create(&PostParams::default(), &pod).await?;
                }
                tracing::info!(pool = %g.name, created = n, "added pods");
            }
            Action::Retire(n) => self.retire(g, n).await?,
            Action::Hold => {}
        }
        Ok(obs)
    }

    /// Removes idle pods. Each is first taken out of the ready set atomically, so a pod a client
    /// is claiming at the same moment is never deleted.
    async fn retire(&self, g: &Group<'_>, n: u64) -> Result<()> {
        let selector = ListParams::default().labels(&format!("{POOL_LABEL}={}", g.name));
        let pods: Vec<String> = self
            .pods
            .list(&selector)
            .await?
            .items
            .into_iter()
            .filter_map(|p| p.metadata.name)
            .collect();
        let mut retired = 0;
        for pod_name in pods {
            if retired == n {
                break;
            }
            if self
                .store
                .retire_ready(&g.name, &(g.registered_as)(&pod_name))
                .await?
            {
                self.delete_pod(&pod_name).await;
                retired += 1;
            }
        }
        tracing::info!(pool = %g.name, retired, "removed idle pods");
        Ok(())
    }

    pub async fn delete_pod(&self, name: &str) {
        if let Err(e) = self.pods.delete(name, &DeleteParams::default()).await {
            tracing::debug!(pod = name, error = %e, "pod delete failed");
        }
    }
}

const TEMPLATE_LABEL: &str = "hearth.dev/template";

/// A short, stable hash of a pod template, so pods made from an older one can be found.
pub fn template_hash(pod: &Pod) -> String {
    use sha2::{Digest, Sha256};
    let json = serde_json::to_vec(pod).unwrap_or_default();
    hex::encode(&Sha256::digest(&json)[..8])
}

fn status_of(obs: Observed) -> PoolStatus {
    PoolStatus {
        ready: obs.ready,
        busy: obs.leased,
        starting: obs.starting(),
        queued: obs.queued,
        message: None,
    }
}
