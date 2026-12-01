//! Hosts: the Macs and other machines that run a `hearth-agent`. iOS capacity grows by adding
//! Macs, not Kubernetes nodes, so hosts are managed from the farm itself: an admin creates a host,
//! pastes a one-time join command on the machine, and then chooses which simulators and emulators
//! it runs. The agent picks the plan up from its heartbeat answer.
//!
//! Redis layout (under the farm prefix):
//! - `hosts` hash: host name → [`HostRecord`] JSON (written only by admin actions)
//! - `host:<name>:live` hash: what the agent last said (heartbeat time, agent URL, facts)
//! - `host:<name>:devices` set: device ids the host reported last
//! - `hosts:seen` set: every host that has sent a heartbeat
//! - `hosttokens` hash: token hash → host (tokens of joined hosts; Secret tokens live elsewhere)
//! - `joincode:<hash>`: host name, expires after [`JOIN_CODE_TTL_MS`]
//! - `devicepools:managed` hash: pool name → [`PoolSpec`] JSON (pools made from the farm)
//! - `admins` set: teams that may manage hosts

use std::collections::HashMap;

use anyhow::{Result, bail};
use redis::AsyncCommands;
use serde::{Deserialize, Serialize};

use crate::auth::{hash_key, random_token};
use crate::devices::DevicePoolInfo;
use crate::store::{Store, now_ms};

pub const JOIN_CODE_PREFIX: &str = "hj_";
pub const HOST_TOKEN_PREFIX: &str = "hat_";
pub const JOIN_CODE_TTL_MS: u64 = 60 * 60 * 1000;

/// What a host is set to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HostMode {
    /// Takes sessions.
    #[default]
    Active,
    /// Finishes running sessions, takes no new ones.
    Draining,
}

/// A host made from the farm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HostRecord {
    pub name: String,
    #[serde(default)]
    pub mode: HostMode,
    #[serde(default)]
    pub plan: Vec<PlanEntry>,
    pub created_ms: u64,
    #[serde(default)]
    pub joined_ms: Option<u64>,
    /// When the newest join code stops working (none once the host joined with it).
    #[serde(default)]
    pub join_expires_ms: Option<u64>,
    #[serde(default)]
    pub token_hash: Option<String>,
    /// The newest join code (hashed); a new one cancels it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_code_hash: Option<String>,
}

/// "Run `count` devices of pool `pool` on this host."
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    pub pool: String,
    pub count: u16,
}

/// A device pool created from the farm: what each of its devices is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PoolSpec {
    pub name: String,
    /// `ios` or `android`.
    pub platform: String,
    /// iOS: simulator device type, e.g. `iPhone 17`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_type: Option<String>,
    /// iOS: runtime, e.g. `iOS 27.2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    /// Android: the AVD every host runs for this pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avd: Option<String>,
}

impl PoolSpec {
    pub fn info(&self) -> DevicePoolInfo {
        let (device_name, os_version) = match self.platform.as_str() {
            "ios" => (
                self.device_type.clone().unwrap_or_default(),
                self.runtime
                    .as_deref()
                    .map(|r| r.trim_start_matches("iOS ").to_string())
                    .unwrap_or_default(),
            ),
            _ => (self.avd.clone().unwrap_or_default(), String::new()),
        };
        DevicePoolInfo {
            name: self.name.clone(),
            platform: self.platform.clone(),
            device_name,
            os_version,
            max_sessions: 0,
            queue_timeout_secs: 300,
            idle_timeout_secs: 300,
        }
    }

    /// A pool name from what the devices are, e.g. `iphone-17-ios-27-2`.
    pub fn suggested_name(&self) -> String {
        let base = match self.platform.as_str() {
            "ios" => format!(
                "{} {}",
                self.device_type.as_deref().unwrap_or("ios"),
                self.runtime.as_deref().unwrap_or("")
            ),
            _ => self.avd.clone().unwrap_or_else(|| "android".into()),
        };
        slug(&base)
    }
}

/// What a host can do, as its agent reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HostFacts {
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub cpus: u32,
    #[serde(default)]
    pub memory_mb: u64,
    #[serde(default)]
    pub agent_version: String,
    #[serde(default)]
    pub xcode: Option<String>,
    /// Installed simulator runtimes, e.g. `iOS 27.2`.
    #[serde(default)]
    pub ios_runtimes: Vec<String>,
    /// Simulator device types, e.g. `iPhone 17`.
    #[serde(default)]
    pub ios_device_types: Vec<String>,
    #[serde(default)]
    pub android_avds: Vec<String>,
}

/// Rough cost of one simulator or emulator: two cores and 3 GiB, with 4 GiB kept for the OS.
pub const CORES_PER_DEVICE: u32 = 2;
pub const MB_PER_DEVICE: u64 = 3 * 1024;
pub const MB_RESERVED: u64 = 4 * 1024;

impl HostFacts {
    /// How many devices this host should run at most.
    pub fn capacity(&self) -> u32 {
        if self.cpus == 0 || self.memory_mb == 0 {
            return 0;
        }
        let by_cpu = self.cpus / CORES_PER_DEVICE;
        let by_mem = (self.memory_mb.saturating_sub(MB_RESERVED) / MB_PER_DEVICE) as u32;
        by_cpu.min(by_mem)
    }
}

/// What an agent reported last.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostLive {
    pub heartbeat_ms: u64,
    pub agent_url: String,
    pub facts: Option<HostFacts>,
    /// Whether the gateway could call the agent the last time it tried.
    pub reachable: Option<bool>,
    pub reach_error: Option<String>,
    pub checked_ms: u64,
}

/// One device group of a plan, as an agent needs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanGroup {
    pub pool: String,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avd: Option<String>,
    pub count: u16,
}

/// Lowercase letters, digits and single dashes.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(48).collect()
}

/// Host and pool names: 1-48 of `[a-z0-9-]`, starting with a letter or digit.
pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Why a plan does not fit a host, in words a person can act on.
pub fn check_plan(
    plan: &[PlanEntry],
    pools: &HashMap<String, PoolSpec>,
    facts: Option<&HostFacts>,
) -> std::result::Result<(), String> {
    let mut total: u32 = 0;
    for e in plan {
        if e.count == 0 {
            return Err(format!("{}: count must be at least 1", e.pool));
        }
        let Some(spec) = pools.get(&e.pool) else {
            return Err(format!("no device pool named {:?}", e.pool));
        };
        total += u32::from(e.count);
        let Some(f) = facts else { continue };
        match spec.platform.as_str() {
            "ios" => {
                if f.os != "macos" {
                    return Err(format!(
                        "{}: iOS simulators need a Mac; this host runs {}",
                        e.pool, f.os
                    ));
                }
                let dt = spec.device_type.as_deref().unwrap_or_default();
                if !f.ios_device_types.iter().any(|t| t == dt) {
                    return Err(format!(
                        "{}: this Mac has no simulator type {dt:?} (update Xcode?)",
                        e.pool
                    ));
                }
                let rt = spec.runtime.as_deref().unwrap_or_default();
                if !f.ios_runtimes.iter().any(|r| r == rt) {
                    return Err(format!(
                        "{}: runtime {rt:?} is not installed on this Mac (Xcode → Settings → Components)",
                        e.pool
                    ));
                }
            }
            "android" => {
                let avd = spec.avd.as_deref().unwrap_or_default();
                if !f.android_avds.iter().any(|a| a == avd) {
                    return Err(format!(
                        "{}: this host has no Android virtual device {avd:?}",
                        e.pool
                    ));
                }
            }
            other => return Err(format!("{}: unknown platform {other:?}", e.pool)),
        }
    }
    if let Some(f) = facts {
        let cap = f.capacity();
        if total > cap {
            return Err(format!(
                "{total} devices is more than this host can run well: {} cores and {} GiB leave room for {cap}",
                f.cpus,
                f.memory_mb / 1024
            ));
        }
    }
    Ok(())
}

/// The plan as device groups for the agent; entries whose pool is gone are left out.
pub fn plan_groups(plan: &[PlanEntry], pools: &HashMap<String, PoolSpec>) -> Vec<PlanGroup> {
    plan.iter()
        .filter_map(|e| {
            let s = pools.get(&e.pool)?;
            Some(PlanGroup {
                pool: s.name.clone(),
                platform: s.platform.clone(),
                device_type: s.device_type.clone(),
                runtime: s.runtime.clone(),
                avd: s.avd.clone(),
                count: e.count,
            })
        })
        .collect()
}

impl Store {
    fn hosts_key(&self) -> String {
        self.keys().k("hosts")
    }
    fn host_live_key(&self, host: &str) -> String {
        self.keys().k(&format!("host:{host}:live"))
    }
    pub(crate) fn host_devices_key(&self, host: &str) -> String {
        self.keys().k(&format!("host:{host}:devices"))
    }
    fn host_tokens_key(&self) -> String {
        self.keys().k("hosttokens")
    }
    fn join_code_key(&self, hash: &str) -> String {
        self.keys().k(&format!("joincode:{hash}"))
    }
    fn managed_pools_key(&self) -> String {
        self.keys().k("devicepools:managed")
    }
    fn hosts_seen_key(&self) -> String {
        self.keys().k("hosts:seen")
    }
    fn admins_key(&self) -> String {
        self.keys().k("admins")
    }

    // ---- admins ----

    pub async fn replace_admin_teams(&self, teams: &[String]) -> Result<()> {
        let key = self.admins_key();
        let mut pipe = redis::pipe();
        pipe.atomic().del(&key);
        if !teams.is_empty() {
            pipe.sadd(&key, teams);
        }
        let _: () = pipe.query_async(&mut self.c()).await?;
        Ok(())
    }

    pub async fn is_admin(&self, team: &str) -> Result<bool> {
        Ok(self.c().sismember(self.admins_key(), team).await?)
    }

    // ---- host records ----

    pub async fn hosts(&self) -> Result<Vec<HostRecord>> {
        let m: HashMap<String, String> = self.c().hgetall(self.hosts_key()).await?;
        let mut out: Vec<HostRecord> = m
            .values()
            .filter_map(|j| serde_json::from_str(j).ok())
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub async fn host(&self, name: &str) -> Result<Option<HostRecord>> {
        let j: Option<String> = self.c().hget(self.hosts_key(), name).await?;
        Ok(j.and_then(|j| serde_json::from_str(&j).ok()))
    }

    pub async fn save_host(&self, rec: &HostRecord) -> Result<()> {
        let _: () = self
            .c()
            .hset(self.hosts_key(), &rec.name, serde_json::to_string(rec)?)
            .await?;
        Ok(())
    }

    /// Creates a host; false if the name is taken.
    pub async fn create_host(&self, rec: &HostRecord) -> Result<bool> {
        Ok(self
            .c()
            .hset_nx(self.hosts_key(), &rec.name, serde_json::to_string(rec)?)
            .await?)
    }

    /// Issues a one-time join code for a host and records when it expires.
    pub async fn new_join_code(&self, host: &str) -> Result<(String, u64)> {
        let Some(mut rec) = self.host(host).await? else {
            bail!("no host {host}");
        };
        let code = format!("{JOIN_CODE_PREFIX}{}", random_token(24));
        let expires = now_ms() + JOIN_CODE_TTL_MS;
        rec.join_expires_ms = Some(expires);
        let previous = rec.join_code_hash.replace(hash_key(&code));
        let mut pipe = redis::pipe();
        if let Some(old) = previous {
            // Only the newest command works.
            pipe.del(self.join_code_key(&old)).ignore();
        }
        let _: () = pipe
            .atomic()
            .cmd("SET")
            .arg(self.join_code_key(&hash_key(&code)))
            .arg(host)
            .arg("PX")
            .arg(JOIN_CODE_TTL_MS)
            .ignore()
            .hset(self.hosts_key(), host, serde_json::to_string(&rec)?)
            .ignore()
            .query_async(&mut self.c())
            .await?;
        Ok((code, expires))
    }

    /// Trades a join code for a host token. None if the code is unknown, used or expired.
    pub async fn join_host(&self, code: &str) -> Result<Option<(String, String)>> {
        // GETDEL makes the code single-use even when two machines race with it.
        let host: Option<String> = redis::cmd("GETDEL")
            .arg(self.join_code_key(&hash_key(code)))
            .query_async(&mut self.c())
            .await?;
        let Some(host) = host else { return Ok(None) };
        let Some(mut rec) = self.host(&host).await? else {
            return Ok(None);
        };
        let token = format!("{HOST_TOKEN_PREFIX}{}", random_token(32));
        let hash = hash_key(&token);
        let old = rec.token_hash.replace(hash.clone());
        rec.joined_ms = Some(now_ms());
        rec.join_expires_ms = None;
        rec.join_code_hash = None;
        let mut pipe = redis::pipe();
        pipe.atomic();
        if let Some(old) = old {
            pipe.hdel(self.host_tokens_key(), old);
        }
        pipe.hset(self.host_tokens_key(), &hash, &host).hset(
            self.hosts_key(),
            &host,
            serde_json::to_string(&rec)?,
        );
        let _: () = pipe.query_async(&mut self.c()).await?;
        Ok(Some((host, token)))
    }

    pub async fn host_for_host_token_hash(&self, hash: &str) -> Result<Option<String>> {
        Ok(self.c().hget(self.host_tokens_key(), hash).await?)
    }

    /// Forgets a host: its record, token, live data and device records. Returns the sessions
    /// that were running on it.
    pub async fn remove_host(&self, name: &str) -> Result<Vec<String>> {
        let rec = self.host(name).await?;
        let sessions = self.forget_host_devices(name, &[]).await?;
        let mut pipe = redis::pipe();
        pipe.atomic()
            .hdel(self.hosts_key(), name)
            .del(self.host_live_key(name))
            .del(self.host_devices_key(name))
            .srem(self.hosts_seen_key(), name);
        if let Some(h) = rec.and_then(|r| r.token_hash) {
            pipe.hdel(self.host_tokens_key(), h);
        }
        let _: () = pipe.query_async(&mut self.c()).await?;
        Ok(sessions)
    }

    /// Deletes device records of a host that are not in `keep`. Returns sessions they held.
    pub async fn forget_host_devices(&self, host: &str, keep: &[String]) -> Result<Vec<String>> {
        let ids: Vec<String> = self.c().smembers(self.host_devices_key(host)).await?;
        let mut sessions = Vec::new();
        for id in ids.iter().filter(|id| !keep.contains(id)) {
            if let Some(d) = self.device(id).await? {
                if d.host != host {
                    continue;
                }
                if let Some(s) = d.session.filter(|_| d.state == "leased") {
                    sessions.push(s);
                }
                let _: () = redis::pipe()
                    .atomic()
                    .srem(self.keys().ready(&d.pool), id)
                    .srem(self.keys().leased(&d.pool), id)
                    .del(self.keys().pod(id))
                    .query_async(&mut self.c())
                    .await?;
            }
            let _: () = self.c().srem(self.host_devices_key(host), id).await?;
        }
        Ok(sessions)
    }

    pub(crate) async fn note_host_devices(&self, host: &str, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let _: () = self.c().sadd(self.host_devices_key(host), ids).await?;
        Ok(())
    }

    pub async fn host_device_ids(&self, host: &str) -> Result<Vec<String>> {
        Ok(self.c().smembers(self.host_devices_key(host)).await?)
    }

    // ---- live data ----

    pub async fn record_host_live(
        &self,
        host: &str,
        agent_url: &str,
        facts: Option<&HostFacts>,
    ) -> Result<()> {
        let key = self.host_live_key(host);
        let mut pipe = redis::pipe();
        pipe.hset(&key, "heartbeatMs", now_ms())
            .hset(&key, "agentUrl", agent_url)
            .sadd(self.hosts_seen_key(), host);
        if let Some(f) = facts {
            pipe.hset(&key, "facts", serde_json::to_string(f)?);
        }
        let _: () = pipe.query_async(&mut self.c()).await?;
        Ok(())
    }

    pub async fn record_host_reach(&self, host: &str, err: Option<&str>) -> Result<()> {
        let key = self.host_live_key(host);
        let _: () = redis::pipe()
            .hset(&key, "reachable", u8::from(err.is_none()))
            .hset(&key, "reachError", err.unwrap_or(""))
            .hset(&key, "checkedMs", now_ms())
            .query_async(&mut self.c())
            .await?;
        Ok(())
    }

    pub async fn host_live(&self, host: &str) -> Result<Option<HostLive>> {
        let m: HashMap<String, String> = self.c().hgetall(self.host_live_key(host)).await?;
        if m.is_empty() {
            return Ok(None);
        }
        let get = |k: &str| m.get(k).cloned().unwrap_or_default();
        Ok(Some(HostLive {
            heartbeat_ms: get("heartbeatMs").parse().unwrap_or_default(),
            agent_url: get("agentUrl"),
            facts: m.get("facts").and_then(|f| serde_json::from_str(f).ok()),
            reachable: m.get("reachable").map(|v| v == "1"),
            reach_error: m.get("reachError").cloned().filter(|e| !e.is_empty()),
            checked_ms: get("checkedMs").parse().unwrap_or_default(),
        }))
    }

    /// Every host that has sent a heartbeat (managed or configured with a Secret token).
    pub async fn live_host_names(&self) -> Result<Vec<String>> {
        let mut out: Vec<String> = self.c().smembers(self.hosts_seen_key()).await?;
        out.sort();
        Ok(out)
    }

    /// When the longest-waiting client of a pool joined its queue.
    pub async fn oldest_waiter_ms(&self, pool: &str) -> Result<Option<u64>> {
        let v: Vec<(String, f64)> = self
            .c()
            .zrange_withscores(self.keys().queue(pool), 0, 0)
            .await?;
        Ok(v.first().map(|(_, score)| *score as u64))
    }

    // ---- managed pools ----

    pub async fn managed_pools(&self) -> Result<HashMap<String, PoolSpec>> {
        let m: HashMap<String, String> = self.c().hgetall(self.managed_pools_key()).await?;
        Ok(m.into_iter()
            .filter_map(|(k, v)| Some((k, serde_json::from_str(&v).ok()?)))
            .collect())
    }

    pub async fn save_managed_pool(&self, spec: &PoolSpec) -> Result<()> {
        let _: () = self
            .c()
            .hset(
                self.managed_pools_key(),
                &spec.name,
                serde_json::to_string(spec)?,
            )
            .await?;
        Ok(())
    }

    /// Removes a pool made from the farm, and the record of devices having reported to it.
    pub async fn delete_managed_pool(&self, name: &str) -> Result<()> {
        let _: () = redis::pipe()
            .atomic()
            .hdel(self.managed_pools_key(), name)
            .hdel(self.keys().k("devicepools:seen"), name)
            .query_async(&mut self.c())
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac(cpus: u32, gib: u64) -> HostFacts {
        HostFacts {
            os: "macos".into(),
            cpus,
            memory_mb: gib * 1024,
            ios_runtimes: vec!["iOS 27.2".into()],
            ios_device_types: vec!["iPhone 17".into(), "iPad Air 11-inch (M4)".into()],
            ..Default::default()
        }
    }

    fn pools() -> HashMap<String, PoolSpec> {
        let spec = PoolSpec {
            name: "iphone-17-ios-27-2".into(),
            platform: "ios".into(),
            device_type: Some("iPhone 17".into()),
            runtime: Some("iOS 27.2".into()),
            avd: None,
        };
        HashMap::from([(spec.name.clone(), spec)])
    }

    fn entry(count: u16) -> PlanEntry {
        PlanEntry {
            pool: "iphone-17-ios-27-2".into(),
            count,
        }
    }

    #[test]
    fn capacity_is_bounded_by_cores_and_memory() {
        assert_eq!(mac(10, 32).capacity(), 5);
        assert_eq!(mac(24, 16).capacity(), 4);
        assert_eq!(mac(8, 4).capacity(), 0);
        assert_eq!(HostFacts::default().capacity(), 0);
    }

    #[test]
    fn a_plan_must_fit_the_mac() {
        let p = pools();
        assert!(check_plan(&[entry(3)], &p, Some(&mac(10, 32))).is_ok());
        let err = check_plan(&[entry(6)], &p, Some(&mac(10, 32))).unwrap_err();
        assert!(err.contains("room for 5"), "{err}");
        // Before the agent first reports, only the pools are checked.
        assert!(check_plan(&[entry(6)], &p, None).is_ok());
    }

    #[test]
    fn a_plan_needs_installed_runtimes_and_a_mac() {
        let p = pools();
        let mut f = mac(10, 32);
        f.ios_runtimes.clear();
        assert!(
            check_plan(&[entry(1)], &p, Some(&f))
                .unwrap_err()
                .contains("not installed")
        );
        let mut linux = mac(10, 32);
        linux.os = "linux".into();
        assert!(
            check_plan(&[entry(1)], &p, Some(&linux))
                .unwrap_err()
                .contains("need a Mac")
        );
        let unknown = PlanEntry {
            pool: "nope".into(),
            count: 1,
        };
        assert!(check_plan(&[unknown], &p, None).is_err());
        assert!(check_plan(&[entry(0)], &p, None).is_err());
    }

    #[test]
    fn pool_names_come_from_the_device() {
        let p = &pools()["iphone-17-ios-27-2"];
        assert_eq!(p.suggested_name(), "iphone-17-ios-27-2");
        assert_eq!(
            slug("iPad Air 11-inch (M4) iOS 27.2"),
            "ipad-air-11-inch-m4-ios-27-2"
        );
        assert!(valid_name("mac-2"));
        assert!(!valid_name("Mac 2"));
        assert!(!valid_name("-x"));
        assert!(!valid_name(""));
        let info = p.info();
        assert_eq!(
            (info.device_name.as_str(), info.os_version.as_str()),
            ("iPhone 17", "27.2")
        );
    }

    #[test]
    fn plan_groups_skip_pools_that_are_gone() {
        let g = plan_groups(
            &[
                entry(2),
                PlanEntry {
                    pool: "gone".into(),
                    count: 1,
                },
            ],
            &pools(),
        );
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].device_type.as_deref(), Some("iPhone 17"));
        assert_eq!(g[0].count, 2);
    }
}
