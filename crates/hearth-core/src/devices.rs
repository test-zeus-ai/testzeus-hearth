//! Devices in Redis. A device is stored like a browser pod (`pod:<id>`, the pool's `ready` and
//! `leased` sets), so the same fair-queue claim script hands out both. Agents report devices by
//! heartbeat; the gateway owns the `leased` state while a session runs.

use std::collections::HashMap;

use anyhow::Result;
use redis::{AsyncCommands, Script};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::store::{Store, now_ms};

/// One device as an agent reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceReport {
    pub id: String,
    pub pool: String,
    pub platform: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub os_version: String,
    pub state: String,
    pub appium_url: String,
    #[serde(default)]
    pub caps: Map<String, Value>,
    #[serde(default)]
    pub session: Option<String>,
}

/// An agent's heartbeat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heartbeat {
    pub host: String,
    pub agent_url: String,
    pub agent_token: String,
    pub devices: Vec<DeviceReport>,
    /// What the host can run; agents send it now and then, not on every beat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<crate::hosts::HostFacts>,
}

/// What the gateway needs to drive a device.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub host: String,
    pub pool: String,
    pub platform: String,
    pub device_name: String,
    pub os_version: String,
    pub state: String,
    pub appium_url: String,
    pub agent_url: String,
    pub agent_token: String,
    pub caps: Map<String, Value>,
    pub session: Option<String>,
    pub heartbeat_ms: u64,
}

impl DeviceInfo {
    /// A device from its record; None for a browser pod or a missing record.
    fn from_fields(m: &HashMap<String, String>) -> Option<Self> {
        if m.get("kind").map(String::as_str) != Some("device") {
            return None;
        }
        let get = |k: &str| m.get(k).cloned().unwrap_or_default();
        Some(Self {
            id: get("name"),
            host: get("host"),
            pool: get("pool"),
            platform: get("platform"),
            device_name: get("deviceName"),
            os_version: get("osVersion"),
            state: get("state"),
            appium_url: get("appiumUrl"),
            agent_url: get("addr"),
            agent_token: get("token"),
            caps: serde_json::from_str(&get("caps")).unwrap_or_default(),
            session: m.get("session").cloned(),
            heartbeat_ms: get("heartbeatMs").parse().unwrap_or_default(),
        })
    }
}

/// A device pool as the gateway sees it: from heartbeats, with limits from a `DevicePool`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevicePoolInfo {
    pub name: String,
    pub platform: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub os_version: String,
    #[serde(default)]
    pub max_sessions: u32,
    #[serde(default = "default_queue_timeout")]
    pub queue_timeout_secs: u64,
    #[serde(default = "default_idle")]
    pub idle_timeout_secs: u64,
}

fn default_queue_timeout() -> u64 {
    300
}
fn default_idle() -> u64 {
    300
}

/// An uploaded app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRecord {
    pub sha256: String,
    pub name: String,
    pub size: u64,
    pub uploaded_ms: u64,
    pub r#ref: String,
}

pub const APP_REF_PREFIX: &str = "hearth:app:";

// KEYS: pod key, ready set, leased set. ARGV: id, pool, state, session, fields json, now.
// The agent's view wins unless the gateway holds the device for a session.
const UPSERT: &str = r#"
local key, ready, leased = KEYS[1], KEYS[2], KEYS[3]
local id, pool, reported, session = ARGV[1], ARGV[2], ARGV[3], ARGV[4]
local fields, now = cjson.decode(ARGV[5]), ARGV[6]
-- Check ownership before writing anything: Redis does not undo writes when a script fails.
if redis.call('EXISTS', key) == 1 then
  local kind, owner = redis.call('HGET', key, 'kind'), redis.call('HGET', key, 'host')
  if kind ~= 'device' or owner ~= fields['host'] then
    return redis.error_reply('device id belongs to someone else')
  end
end
for k, v in pairs(fields) do redis.call('HSET', key, k, v) end
redis.call('HSET', key, 'name', id, 'pool', pool, 'heartbeatMs', now, 'kind', 'device')
local cur = redis.call('HGET', key, 'state')
-- Being retired by the operator: it must not be handed out again.
if cur == 'retiring' then return '' end
if cur == 'leased' then
  -- Right after a claim the agent has not heard of the session yet; only later does
  -- "ready with no session" mean the agent restarted and lost it.
  local leased_at = tonumber(redis.call('HGET', key, 'leasedMs') or '0')
  if reported == 'ready' and session == '' and tonumber(now) - leased_at > 30000 then
    -- The agent lost the session (it restarted): give the device back and say so.
    local lost = redis.call('HGET', key, 'session') or ''
    redis.call('SREM', leased, id)
    redis.call('HSET', key, 'state', 'ready')
    redis.call('HDEL', key, 'session')
    redis.call('SADD', ready, id)
    return lost
  end
  return ''
end
redis.call('HSET', key, 'state', reported)
if reported == 'ready' then
  redis.call('HDEL', key, 'session')
  redis.call('SADD', ready, id)
else
  redis.call('SREM', ready, id)
end
return ''
"#;

// KEYS: ready set. ARGV: device key prefix, now, stale ms.
// One step, so a device that reports again and is claimed meanwhile is not marked offline under its
// session.
const SWEEP_SILENT: &str = r#"
local n = 0
for _, id in ipairs(redis.call('SMEMBERS', KEYS[1])) do
  local key = ARGV[1] .. id
  local seen = tonumber(redis.call('HGET', key, 'heartbeatMs') or '0')
  if tonumber(ARGV[2]) - seen > tonumber(ARGV[3]) then
    redis.call('SREM', KEYS[1], id)
    redis.call('HSET', key, 'state', 'offline')
    n = n + 1
  end
end
return n
"#;

const TAKE_DEVICE_SESSION: &str = r#"
local n = redis.call('ZREM', KEYS[1], ARGV[1])
if n == 1 and redis.call('EXISTS', KEYS[2]) == 1 then
  redis.call('HSET', KEYS[2], 'endingMs', ARGV[2])
end
return n
"#;

impl Store {
    fn dev_pools_key(&self) -> String {
        self.keys().k("devicepools")
    }
    fn dev_pools_seen_key(&self) -> String {
        self.keys().k("devicepools:seen")
    }
    fn agent_tokens_key(&self) -> String {
        self.keys().k("agenttokens")
    }
    fn apps_key(&self, team: &str) -> String {
        self.keys().k(&format!("team:{team}:apps"))
    }
    fn app_owner_key(&self, sha: &str) -> String {
        self.keys().k(&format!("app:{sha}"))
    }
    fn device_sessions_key(&self) -> String {
        self.keys().k("devicesessions")
    }

    /// Records an agent's heartbeat. Returns sessions whose device dropped them. On a draining
    /// host, idle devices are kept out of the ready set.
    pub async fn record_heartbeat(&self, hb: &Heartbeat, draining: bool) -> Result<Vec<String>> {
        let mut lost = Vec::new();
        for d in &hb.devices {
            let reported = if draining && d.state == "ready" {
                "draining"
            } else {
                d.state.as_str()
            };
            let fields = serde_json::json!({
                "host": hb.host,
                "addr": hb.agent_url,
                "token": hb.agent_token,
                "platform": d.platform,
                "deviceName": d.device_name,
                "osVersion": d.os_version,
                "appiumUrl": d.appium_url,
                "caps": serde_json::to_string(&d.caps)?,
                "reported": d.state,
            });
            let k = self.keys();
            let gone: String = Script::new(UPSERT)
                .key(k.pod(&d.id))
                .key(k.ready(&d.pool))
                .key(k.leased(&d.pool))
                .arg(&d.id)
                .arg(&d.pool)
                .arg(reported)
                .arg(d.session.clone().unwrap_or_default())
                .arg(fields.to_string())
                .arg(now_ms())
                .invoke_async(&mut self.c())
                .await?;
            if !gone.is_empty() {
                lost.push(gone);
            }
            let seen = DevicePoolInfo {
                name: d.pool.clone(),
                platform: d.platform.clone(),
                device_name: d.device_name.clone(),
                os_version: d.os_version.clone(),
                ..Default::default()
            };
            let _: () = self
                .c()
                .hset(
                    self.dev_pools_seen_key(),
                    &d.pool,
                    serde_json::to_string(&seen)?,
                )
                .await?;
        }
        // Devices the agent no longer runs (its plan shrank) are forgotten.
        let ids: Vec<String> = hb.devices.iter().map(|d| d.id.clone()).collect();
        lost.extend(self.forget_host_devices(&hb.host, &ids).await?);
        self.note_host_devices(&hb.host, &ids).await?;
        self.record_host_live(&hb.host, &hb.agent_url, hb.facts.as_ref())
            .await?;
        Ok(lost)
    }

    pub async fn device(&self, id: &str) -> Result<Option<DeviceInfo>> {
        let m: HashMap<String, String> = self.c().hgetall(self.keys().pod(id)).await?;
        Ok(DeviceInfo::from_fields(&m))
    }

    /// The devices among `ids` that still have a record, in one round trip.
    pub async fn devices(&self, ids: &[String]) -> Result<Vec<DeviceInfo>> {
        let keys: Vec<String> = ids.iter().map(|id| self.keys().pod(id)).collect();
        let hashes = self.hashes(&keys).await?;
        Ok(hashes.iter().filter_map(DeviceInfo::from_fields).collect())
    }

    /// Hands a leased device back to its agent for a reset; it turns ready on a later heartbeat.
    pub async fn release_device(&self, pool: &str, id: &str) -> Result<()> {
        let _: () = redis::pipe()
            .atomic()
            .srem(self.keys().leased(pool), id)
            .hset(self.keys().pod(id), "state", "resetting")
            .hdel(self.keys().pod(id), "session")
            .query_async(&mut self.c())
            .await?;
        Ok(())
    }

    /// Device pools: every pool an agent reported, with limits from the published `DevicePool`s.
    pub async fn device_pools(&self) -> Result<Vec<DevicePoolInfo>> {
        let configured = self.configured_device_pools().await?;
        let seen: HashMap<String, String> = self.c().hgetall(self.dev_pools_seen_key()).await?;
        let mut out: Vec<DevicePoolInfo> = configured.clone();
        for (name, json) in seen {
            let Ok(s) = serde_json::from_str::<DevicePoolInfo>(&json) else {
                continue;
            };
            match out.iter_mut().find(|p| p.name == name) {
                Some(p) => {
                    if p.device_name.is_empty() {
                        p.device_name = s.device_name;
                    }
                    if p.os_version.is_empty() {
                        p.os_version = s.os_version;
                    }
                    if p.platform.is_empty() {
                        p.platform = s.platform;
                    }
                }
                None => out.push(DevicePoolInfo {
                    queue_timeout_secs: default_queue_timeout(),
                    idle_timeout_secs: default_idle(),
                    ..s
                }),
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// Device pools defined as `DevicePool` resources, and those made from the farm.
    pub async fn configured_device_pools(&self) -> Result<Vec<DevicePoolInfo>> {
        let configured: Option<String> = self.c().get(self.dev_pools_key()).await?;
        let mut out: Vec<DevicePoolInfo> = configured
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        for spec in self.managed_pools().await?.into_values() {
            if !out.iter().any(|p| p.name == spec.name) {
                out.push(spec.info());
            }
        }
        Ok(out)
    }

    pub async fn publish_device_pools(&self, pools: &[DevicePoolInfo]) -> Result<()> {
        let _: () = self
            .c()
            .set(self.dev_pools_key(), serde_json::to_string(pools)?)
            .await?;
        Ok(())
    }

    /// Replaces the agent token table: token hash → host.
    pub async fn replace_agent_tokens(&self, hashes: &HashMap<String, String>) -> Result<()> {
        let key = self.agent_tokens_key();
        let tmp = format!("{key}:next");
        let mut pipe = redis::pipe();
        pipe.atomic().del(&tmp);
        if hashes.is_empty() {
            pipe.del(&key);
        } else {
            pipe.hset_multiple(&tmp, &hashes.iter().collect::<Vec<_>>())
                .rename(&tmp, &key);
        }
        let _: () = pipe.query_async(&mut self.c()).await?;
        Ok(())
    }

    pub async fn host_for_agent_token_hash(&self, hash: &str) -> Result<Option<String>> {
        Ok(self.c().hget(self.agent_tokens_key(), hash).await?)
    }

    // ---- apps ----

    pub async fn save_app(&self, team: &str, app: &AppRecord) -> Result<()> {
        let _: () = redis::pipe()
            .hset(
                self.apps_key(team),
                &app.sha256,
                serde_json::to_string(app)?,
            )
            .sadd(self.app_owner_key(&app.sha256), team)
            .query_async(&mut self.c())
            .await?;
        Ok(())
    }

    pub async fn apps(&self, team: &str) -> Result<Vec<AppRecord>> {
        let m: HashMap<String, String> = self.c().hgetall(self.apps_key(team)).await?;
        let mut v: Vec<AppRecord> = m
            .values()
            .filter_map(|j| serde_json::from_str(j).ok())
            .collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.uploaded_ms));
        Ok(v)
    }

    pub async fn app(&self, team: &str, sha: &str) -> Result<Option<AppRecord>> {
        let j: Option<String> = self.c().hget(self.apps_key(team), sha).await?;
        Ok(j.and_then(|j| serde_json::from_str(&j).ok()))
    }

    // ---- device sessions (idle tracking) ----

    pub async fn touch_device_session(&self, session: &str) -> Result<()> {
        let _: () = self
            .c()
            .zadd(self.device_sessions_key(), session, now_ms())
            .await?;
        Ok(())
    }

    /// Device sessions with no command since `before_ms`.
    pub async fn idle_device_sessions(&self, before_ms: u64) -> Result<Vec<String>> {
        Ok(self
            .c()
            .zrangebyscore(self.device_sessions_key(), 0, before_ms)
            .await?)
    }

    /// Removes a session from idle tracking. True for exactly one caller, so only one gateway
    /// replica ends a given session.
    /// Also stamps `endingMs` on the session, so a heartbeat can finish the job if this gateway
    /// stops half way.
    pub async fn take_device_session(&self, session: &str) -> Result<bool> {
        let n: i64 = Script::new(TAKE_DEVICE_SESSION)
            .key(self.device_sessions_key())
            .key(self.keys().session(session))
            .arg(session)
            .arg(now_ms())
            .invoke_async(&mut self.c())
            .await?;
        Ok(n == 1)
    }

    /// When a gateway started ending this device session, if one did.
    pub async fn device_session_ending_since(&self, session: &str) -> Result<Option<u64>> {
        Ok(self
            .c()
            .hget(self.keys().session(session), "endingMs")
            .await?)
    }

    /// When the device session last saw a command.
    pub async fn device_session_touched(&self, session: &str) -> Result<Option<u64>> {
        let score: Option<f64> = self.c().zscore(self.device_sessions_key(), session).await?;
        Ok(score.map(|s| s as u64))
    }

    /// Takes devices whose agent stopped reporting out of the ready set (they come back with their
    /// next heartbeat). Returns how many were taken out.
    pub async fn sweep_silent_devices(&self, pool: &str, stale_ms: u64) -> Result<usize> {
        Ok(Script::new(SWEEP_SILENT)
            .key(self.keys().ready(pool))
            .arg(self.keys().pod(""))
            .arg(now_ms())
            .arg(stale_ms)
            .invoke_async(&mut self.c())
            .await?)
    }

    /// Drops queue entries whose waiter stopped polling, so they don't count as demand.
    pub async fn prune_queue(&self, pool: &str) -> Result<()> {
        let queue = self.keys().queue(pool);
        let waiters: Vec<String> = self.c().zrange(&queue, 0, -1).await?;
        if waiters.is_empty() {
            return Ok(());
        }
        let mut pipe = redis::pipe();
        for w in &waiters {
            pipe.exists(self.keys().waiter(w));
        }
        let alive: Vec<bool> = pipe.query_async(&mut self.c()).await?;
        let gone: Vec<String> = waiters
            .into_iter()
            .zip(alive)
            .filter_map(|(w, alive)| (!alive).then_some(w))
            .collect();
        if !gone.is_empty() {
            let _: () = self.c().zrem(&queue, gone).await?;
        }
        Ok(())
    }

    /// One raw field of a session record.
    pub async fn session_field(&self, id: &str, field: &str) -> Result<Option<String>> {
        Ok(self.c().hget(self.keys().session(id), field).await?)
    }

    fn waiting_key(&self) -> String {
        self.keys().k("waiting")
    }

    /// Notes that a session is waiting for a browser or device.
    pub async fn mark_waiting(&self, session: &str) -> Result<()> {
        let _: () = self.c().zadd(self.waiting_key(), session, now_ms()).await?;
        Ok(())
    }

    /// The session stopped waiting. True for exactly one caller.
    pub async fn unmark_waiting(&self, session: &str) -> Result<bool> {
        let n: i64 = self.c().zrem(self.waiting_key(), session).await?;
        Ok(n == 1)
    }

    /// Sessions that started waiting before `before_ms` (their gateway died mid-queue).
    pub async fn waiting_since(&self, before_ms: u64) -> Result<Vec<String>> {
        Ok(self
            .c()
            .zrangebyscore(self.waiting_key(), 0, before_ms)
            .await?)
    }

    pub async fn add_session_artifact(&self, id: &str, prefix: &str, name: &str) -> Result<()> {
        let mut names = self
            .session(id)
            .await?
            .map(|s| s.artifacts)
            .unwrap_or_default();
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
            names.sort();
        }
        self.update_session(
            id,
            &[
                ("artifacts", serde_json::to_string(&names)?),
                ("artifactPrefix", prefix.to_string()),
            ],
        )
        .await
    }
}

/// Picks a device pool for a mobile session: by name, else by platform, then device name and OS
/// version when the client gave them.
pub fn choose_device_pool<'a>(
    pools: &'a [DevicePoolInfo],
    platform: &str,
    named: Option<&str>,
    device_name: Option<&str>,
    os_version: Option<&str>,
) -> Result<&'a DevicePoolInfo, String> {
    if let Some(name) = named {
        return pools
            .iter()
            .find(|p| p.name == name && p.platform.eq_ignore_ascii_case(platform))
            .ok_or_else(|| format!("no {platform} device pool named {name:?}"));
    }
    let lower = |s: &str| s.to_ascii_lowercase();
    let mut matches: Vec<&DevicePoolInfo> = pools
        .iter()
        .filter(|p| p.platform.eq_ignore_ascii_case(platform))
        .filter(|p| device_name.is_none_or(|n| lower(&p.device_name).contains(&lower(n))))
        .filter(|p| {
            os_version
                .is_none_or(|v| p.os_version == v || p.os_version.starts_with(&format!("{v}.")))
        })
        .collect();
    matches.sort_by(|a, b| b.os_version.cmp(&a.os_version));
    matches.first().copied().ok_or_else(|| {
        let mut want = platform.to_string();
        if let Some(n) = device_name {
            want.push_str(&format!(" {n:?}"));
        }
        if let Some(v) = os_version {
            want.push_str(&format!(" {v}"));
        }
        format!("this farm has no {want} devices")
    })
}

/// Per-pod tokens: browser pods reach the farm only through the gateway, proving who they are
/// with a token the operator gave them. The token can do nothing beyond that pod's own session.
impl Store {
    fn pod_tokens_key(&self) -> String {
        self.keys().k("podtokens")
    }
    fn pod_token_of_key(&self, pod: &str) -> String {
        self.keys().k(&format!("podtokenof:{pod}"))
    }

    /// Records a new pod's token hash.
    pub async fn set_pod_token(&self, hash: &str, pool: &str, pod: &str) -> Result<()> {
        let _: () = redis::pipe()
            .hset(self.pod_tokens_key(), hash, format!("{pool}|{pod}"))
            .set(self.pod_token_of_key(pod), hash)
            .query_async(&mut self.c())
            .await?;
        Ok(())
    }

    /// `(pool, pod)` for a pod token hash.
    pub async fn pod_for_token_hash(&self, hash: &str) -> Result<Option<(String, String)>> {
        let v: Option<String> = self.c().hget(self.pod_tokens_key(), hash).await?;
        Ok(v.and_then(|v| {
            v.split_once('|')
                .map(|(a, b)| (a.to_string(), b.to_string()))
        }))
    }

    pub async fn forget_pod_token(&self, pod: &str) -> Result<()> {
        let hash: Option<String> = self.c().get(self.pod_token_of_key(pod)).await?;
        let mut pipe = redis::pipe();
        if let Some(h) = hash {
            pipe.hdel(self.pod_tokens_key(), h);
        }
        pipe.del(self.pod_token_of_key(pod));
        let _: () = pipe.query_async(&mut self.c()).await?;
        Ok(())
    }

    /// Forgets the tokens of a pool's pods that no longer exist.
    pub async fn sweep_pod_tokens(
        &self,
        pool: &str,
        existing: &std::collections::HashSet<String>,
    ) -> Result<()> {
        let all: HashMap<String, String> = self.c().hgetall(self.pod_tokens_key()).await?;
        for (hash, owner) in all {
            if let Some((p, pod)) = owner.split_once('|')
                && p == pool
                && !existing.contains(pod)
            {
                let _: () = redis::pipe()
                    .hdel(self.pod_tokens_key(), &hash)
                    .del(self.pod_token_of_key(pod))
                    .query_async(&mut self.c())
                    .await?;
            }
        }
        Ok(())
    }

    /// Marks a pod as having served a session; it may never register as ready again.
    pub async fn mark_pod_used(&self, pod: &str) -> Result<()> {
        let _: () = self
            .c()
            .set_ex(self.keys().k(&format!("podused:{pod}")), 1, 86_400)
            .await?;
        Ok(())
    }

    pub async fn pod_used(&self, pod: &str) -> Result<bool> {
        Ok(self
            .c()
            .exists(self.keys().k(&format!("podused:{pod}")))
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(name: &str, platform: &str, device: &str, os: &str) -> DevicePoolInfo {
        DevicePoolInfo {
            name: name.into(),
            platform: platform.into(),
            device_name: device.into(),
            os_version: os.into(),
            ..Default::default()
        }
    }

    #[test]
    fn matches_device_pools_by_platform_name_and_version() {
        let pools = vec![
            pool("pixel8", "android", "Pixel 8", "15"),
            pool("ipad", "ios", "iPad Air 11-inch", "27.2"),
            pool("iphone", "ios", "iPhone 18 Pro", "27.2"),
        ];
        assert_eq!(
            choose_device_pool(&pools, "ios", None, Some("ipad"), None)
                .unwrap()
                .name,
            "ipad"
        );
        assert_eq!(
            choose_device_pool(&pools, "iOS", None, Some("iPhone"), Some("27"))
                .unwrap()
                .name,
            "iphone"
        );
        assert_eq!(
            choose_device_pool(&pools, "android", None, None, Some("15"))
                .unwrap()
                .name,
            "pixel8"
        );
        assert!(
            choose_device_pool(&pools, "android", None, None, Some("14"))
                .unwrap_err()
                .contains("android 14")
        );
        assert_eq!(
            choose_device_pool(&pools, "ios", Some("ipad"), None, None)
                .unwrap()
                .name,
            "ipad"
        );
        assert!(choose_device_pool(&pools, "android", Some("ipad"), None, None).is_err());
    }
}
