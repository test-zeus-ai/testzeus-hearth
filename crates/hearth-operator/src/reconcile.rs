//! Sizing pools of pods to demand. Browser pools and in-cluster emulator pools share the logic;
//! they differ in the pod they create and how a pod's name maps to what it registers as.

use std::collections::HashSet;

use anyhow::Result;
use hearth_core::store::{PodInfo, now_ms};
use k8s_openapi::api::core::v1::Pod;
use kube::api::{DeleteParams, ListParams, Patch, PatchParams, PostParams};

use crate::Operator;
use crate::crd::{BrowserPool, DevicePool, PoolStatus};
use crate::emulator::{device_id, emulator_pod};
use crate::pod::{POOL_LABEL, browser_pod};
use crate::scaling::{Action, Demand, Limits, MAX_CREATE_PER_PASS, Observed, left_after, plan};

/// One group of pods the operator sizes.
pub struct Group<'a> {
    pub name: String,
    pub template: Pod,
    pub limits: Limits,
    /// What a pod registers as in Redis (browser pods: their name; emulators: a device id).
    pub registered_as: &'a dyn Fn(&str) -> String,
    /// Browser pods get their own token for the gateway; emulator pods use the agent token.
    pub pod_tokens: bool,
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
        self.known = pools;
        self.reconcile_browser_pools(true).await?;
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

    /// Sizes the browser pools: all of them, or only those that may need more pods since they were
    /// last looked at. The second asks Redis one question when nothing happened, so it can run
    /// often. Together with the full pass before them, early passes create no more pods than one
    /// pass may, and a pool that fails is left alone until the next full pass.
    pub async fn reconcile_browser_pools(&mut self, all: bool) -> Result<()> {
        let pools = std::mem::take(&mut self.known);
        let result = self.reconcile_known(&pools, all).await;
        self.known = pools;
        result
    }

    async fn reconcile_known(&mut self, pools: &[BrowserPool], all: bool) -> Result<()> {
        let names: Vec<String> = pools.iter().map(BrowserPool::pool_name).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let demands = self.store.pool_demands(&refs).await?;
        self.seen.retain(|name, _| names.contains(name));
        self.left.retain(|name, _| names.contains(name));
        for ((pool, name), d) in pools.iter().zip(&names).zip(demands) {
            let now = Demand {
                ready: d.counts.ready,
                leased: d.counts.leased,
                queued: d.counts.queued,
                expected: d.expected,
            };
            let before = self.seen.insert(name.clone(), now).unwrap_or_default();
            let left = if all {
                MAX_CREATE_PER_PASS
            } else {
                self.left.get(name).copied().unwrap_or(0)
            };
            if !all && (left == 0 || !now.grew_since(&before)) {
                continue;
            }
            let left = match self.reconcile_browser_pool(pool, left).await {
                Ok(created) => left_after(left, created),
                Err(e) => {
                    tracing::error!(pool = %name, error = %format!("{e:#}"), "pool reconcile failed");
                    0
                }
            };
            self.left.insert(name.clone(), left);
        }
        Ok(())
    }

    /// Sizes one pool, with at most `max_create` new pods. Returns how many it created.
    async fn reconcile_browser_pool(&mut self, pool: &BrowserPool, max_create: u64) -> Result<u64> {
        let s = &pool.spec;
        let same = |n: &str| n.to_string();
        let group = Group {
            name: pool.pool_name(),
            template: browser_pod(pool, &self.defaults),
            limits: Limits {
                warm: s.warm as u64,
                warm_busy_percent: s.warm_busy_percent as u64,
                max_sessions: s.max_sessions as u64,
                scale_down_delay_ms: s.scale_down_delay_seconds * 1000,
                max_create,
            },
            registered_as: &same,
            pod_tokens: true,
        };
        let (obs, created) = self.reconcile_group(&group).await?;
        let status = status_of(obs);
        if pool.status.as_ref() != Some(&status) {
            let patch = serde_json::json!({ "status": status });
            self.pools
                .patch_status(&group.name, &PatchParams::default(), &Patch::Merge(&patch))
                .await?;
        }
        Ok(created)
    }

    async fn reconcile_device_pool(&mut self, pool: &DevicePool) -> Result<()> {
        let name = pool.pool_name();
        let obs = match &pool.spec.cluster {
            Some(cluster) => {
                let pool_name = name.clone();
                let registered = move |pod: &str| device_id(pod, &pool_name);
                let group = Group {
                    name: name.clone(),
                    template: emulator_pod(pool, cluster, &self.defaults),
                    limits: Limits {
                        warm: cluster.warm as u64,
                        warm_busy_percent: 0,
                        max_sessions: pool.spec.max_sessions as u64,
                        scale_down_delay_ms: cluster.scale_down_delay_seconds * 1000,
                        max_create: MAX_CREATE_PER_PASS,
                    },
                    registered_as: &registered,
                    pod_tokens: false,
                };
                self.reconcile_group(&group).await?.0
            }
            // Devices on hosts: nothing to create, just report.
            None => {
                let c = self.store.pool_counts(&name).await?;
                Observed {
                    alive: c.ready + c.leased,
                    ready: c.ready,
                    leased: c.leased,
                    queued: c.queued,
                    ..Default::default()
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
    /// Returns what it saw and how many pods it created.
    pub async fn reconcile_group(&mut self, g: &Group<'_>) -> Result<(Observed, u64)> {
        let selector = ListParams::default().labels(&format!("{POOL_LABEL}={}", g.name));
        let hash = template_hash(&g.template);
        let ready: HashSet<String> = self.store.ready_pods(&g.name).await?.into_iter().collect();
        let leased: HashSet<String> = self.store.leased_pods(&g.name).await?.into_iter().collect();
        let mut alive = HashSet::new();
        let mut finishing = 0;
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
            // Neither idle nor serving: booting, resetting or finishing. Its record says which.
            let record = if ready.contains(&registered) || leased.contains(&registered) {
                None
            } else {
                self.store.pod(&registered).await?
            };
            if phase == "Succeeded" || phase == "Failed" {
                self.store.forget_pod(&g.name, &registered).await?;
                self.delete_pod(&pod_name).await;
            } else if p.metadata.deletion_timestamp.is_some() {
                // Shutting down (a drain, a spot reclaim): a pod with a session finishes it first,
                // so it stays known until it is gone.
                if leased.contains(&registered) {
                    alive.insert(registered);
                }
                continue;
            } else if stale && self.store.retire_ready(&g.name, &registered).await? {
                // An idle pod from an older template (an upgrade): replace it. Busy ones finish first.
                tracing::info!(pool = %g.name, pod = %pod_name, "replacing an out-of-date idle pod");
                self.delete_pod(&pod_name).await;
            } else if !ready.contains(&registered)
                && !leased.contains(&registered)
                && !record.as_ref().is_some_and(heartbeating)
                && age_secs(&p)
                    > if stale {
                        STALE_BOOT_SECS
                    } else {
                        BOOT_DEADLINE_SECS
                    }
            {
                // Never registered: it failed to boot, or it was made for a farm state that is
                // gone (an older template, a Redis restart). It can never serve; replace it.
                tracing::warn!(pool = %g.name, pod = %pod_name, stale, "removing a pod that never became ready");
                self.store.forget_pod(&g.name, &registered).await?;
                self.delete_pod(&pod_name).await;
            } else {
                if g.pod_tokens
                    && let Some(hash) = p
                        .metadata
                        .annotations
                        .as_ref()
                        .and_then(|a| a.get(TOKEN_HASH_ANNOTATION))
                {
                    self.store.set_pod_token(hash, &g.name, &pod_name).await?;
                }
                if record.is_some_and(|r| r.state == "done") {
                    finishing += 1;
                }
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
                self.store.forget_pod_token(&r).await?;
            }
        }
        self.store.prune_queue(&g.name).await?;
        if g.pod_tokens {
            let listed: HashSet<String> = self
                .pods
                .list(&selector)
                .await?
                .items
                .into_iter()
                .filter_map(|p| p.metadata.name)
                .collect();
            self.store.sweep_pod_tokens(&g.name, &listed).await?;
        }
        let d = self.store.pool_demands(&[&g.name]).await?;
        let d = d.first().copied().unwrap_or_default();
        let obs = Observed {
            alive: alive.len() as u64,
            ready: d.counts.ready,
            leased: d.counts.leased,
            queued: d.counts.queued,
            expected: d.expected,
            finishing,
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
        let mut created = 0;
        match action {
            Action::Create(n) => {
                for _ in 0..n {
                    self.create_pod(g, &hash).await?;
                }
                created = n;
                tracing::info!(pool = %g.name, created, "added pods");
            }
            Action::Retire(n) => self.retire(g, n).await?,
            Action::Hold => {}
        }
        Ok((obs, created))
    }

    /// Creates one pod from the group's template, with its own name and (browser pods) token.
    async fn create_pod(&self, g: &Group<'_>, hash: &str) -> Result<()> {
        let mut pod = g.template.clone();
        let name = format!("{}-{}", g.name, hearth_core::auth::random_token(4));
        pod.metadata.generate_name = None;
        pod.metadata.name = Some(name.clone());
        pod.metadata
            .labels
            .get_or_insert_with(Default::default)
            .insert(TEMPLATE_LABEL.into(), hash.to_string());
        if g.pod_tokens {
            let token = hearth_core::auth::random_token(32);
            let hash = hearth_core::auth::hash_key(&token);
            self.store.set_pod_token(&hash, &g.name, &name).await?;
            // The hash (never the token) also lives on the pod, so it can be published again if
            // Redis loses its state.
            pod.metadata
                .annotations
                .get_or_insert_with(Default::default)
                .insert(TOKEN_HASH_ANNOTATION.into(), hash);
            if let Some(c) = pod.spec.as_mut().and_then(|s| s.containers.first_mut()) {
                c.env
                    .get_or_insert_with(Vec::new)
                    .push(crate::pod::env("HEARTH_POD_TOKEN", token));
            }
        }
        self.pods.create(&PostParams::default(), &pod).await?;
        Ok(())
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
        let _ = self.store.forget_pod_token(name).await;
        if let Err(e) = self.pods.delete(name, &DeleteParams::default()).await {
            tracing::debug!(pod = name, error = %e, "pod delete failed");
        }
    }
}

const TEMPLATE_LABEL: &str = "hearth.testzeus.com/template";
const TOKEN_HASH_ANNOTATION: &str = "hearth.testzeus.com/token-sha256";
/// A pod that has not registered this long after it was created will not.
const BOOT_DEADLINE_SECS: i64 = 600;
/// The same for a pod from an older template, which should be replaced quickly.
const STALE_BOOT_SECS: i64 = 90;

/// True if the pod or device has reported in within the last minute (it may be resetting or
/// finishing, which is neither ready nor leased).
fn heartbeating(p: &PodInfo) -> bool {
    now_ms().saturating_sub(p.heartbeat_ms) < 60_000
}

fn age_secs(p: &Pod) -> i64 {
    let created = p
        .metadata
        .creation_timestamp
        .as_ref()
        .map(|t| t.0.as_second());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    created.map_or(0, |c| now - c)
}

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
