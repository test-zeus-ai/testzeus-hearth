//! Shared farm state in Redis. Every change that more than one process can race on is a Lua
//! script, so any number of gateway replicas, nodes and the operator can run at once.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use redis::aio::ConnectionManager;
use redis::{AsyncCommands, Script};
use serde::{Deserialize, Serialize};

use crate::model::{PoolInfo, SessionState, Video};

/// A node that misses heartbeats for this long is no longer handed out.
pub const POD_STALE_MS: u64 = 15_000;
/// A queued request that stops polling for this long loses its place.
pub const WAITER_TTL_MS: u64 = 5_000;
/// Finished sessions are kept for listing and artifacts for this long.
pub const SESSION_RETENTION_SECS: u64 = 7 * 24 * 3600;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// Key names, all under one prefix so several farms can share a Redis.
#[derive(Debug, Clone)]
pub struct Keys {
    prefix: String,
}

impl Keys {
    pub fn new(prefix: impl Into<String>) -> Self {
        let mut prefix = prefix.into();
        if !prefix.is_empty() && !prefix.ends_with(':') {
            prefix.push(':');
        }
        Self { prefix }
    }
    pub fn prefix(&self) -> &str {
        &self.prefix
    }
    pub(crate) fn k(&self, rest: &str) -> String {
        format!("{}{rest}", self.prefix)
    }
    pub fn pools(&self) -> String {
        self.k("pools")
    }
    pub fn api_keys(&self) -> String {
        self.k("apikeys")
    }
    pub fn team(&self, team: &str) -> String {
        self.k(&format!("team:{team}"))
    }
    pub fn team_active(&self, team: &str) -> String {
        self.k(&format!("team:{team}:active"))
    }
    pub fn team_sessions(&self, team: &str) -> String {
        self.k(&format!("team:{team}:sessions"))
    }
    pub fn ready(&self, pool: &str) -> String {
        self.k(&format!("pool:{pool}:ready"))
    }
    pub fn leased(&self, pool: &str) -> String {
        self.k(&format!("pool:{pool}:leased"))
    }
    pub fn queue(&self, pool: &str) -> String {
        self.k(&format!("pool:{pool}:queue"))
    }
    /// Sessions announced ahead of time: see [`Store::expect_sessions`].
    pub fn expected(&self, pool: &str) -> String {
        self.k(&format!("pool:{pool}:expected"))
    }
    pub fn waiter(&self, id: &str) -> String {
        self.k(&format!("waiter:{id}"))
    }
    pub fn pod(&self, pod: &str) -> String {
        self.k(&format!("pod:{pod}"))
    }
    pub fn session(&self, id: &str) -> String {
        self.k(&format!("session:{id}"))
    }
    pub fn ui_session(&self, id: &str) -> String {
        self.k(&format!("ui:{id}"))
    }
}

/// A browser pod as it registered itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodInfo {
    pub name: String,
    pub pool: String,
    /// `host:port` the gateway dials.
    pub addr: String,
    /// Secret the gateway must present to the pod.
    pub token: String,
    pub state: String,
    pub session: Option<String>,
    pub heartbeat_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// The waiter got this pod.
    Pod(String),
    /// Still waiting; `position` is 0 for the head of the queue.
    Waiting { position: u64 },
}

/// One session, as listed by the API and UI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRecord {
    pub id: String,
    pub team: String,
    pub pool: String,
    pub engine: String,
    pub protocol: String,
    pub state: String,
    pub pod: Option<String>,
    pub client: Option<String>,
    /// A name the client gave the session, e.g. the test case, to find it again.
    pub name: Option<String>,
    /// `off` when the client asked for no recording.
    pub video: Option<Video>,
    pub created_ms: u64,
    pub started_ms: Option<u64>,
    pub ended_ms: Option<u64>,
    pub error: Option<String>,
    /// Artifact names under the session's storage prefix, e.g. `video.mp4`.
    pub artifacts: Vec<String>,
    /// Storage prefix of the session's artifacts.
    pub artifact_prefix: Option<String>,
    /// Why some of the session's files are missing. Says nothing about the session itself.
    pub artifact_error: Option<String>,
}

impl SessionRecord {
    fn to_fields(&self) -> Vec<(&'static str, String)> {
        let mut f = vec![
            ("id", self.id.clone()),
            ("team", self.team.clone()),
            ("pool", self.pool.clone()),
            ("engine", self.engine.clone()),
            ("protocol", self.protocol.clone()),
            ("state", self.state.clone()),
            ("createdMs", self.created_ms.to_string()),
            (
                "artifacts",
                serde_json::to_string(&self.artifacts).unwrap_or_default(),
            ),
        ];
        let opt = |name, v: &Option<String>| v.clone().map(|v| (name, v));
        f.extend(opt("pod", &self.pod));
        f.extend(opt("client", &self.client));
        f.extend(opt("name", &self.name));
        f.extend(self.video.map(|v| ("video", v.as_str().to_string())));
        f.extend(opt("error", &self.error));
        f.extend(opt("artifactPrefix", &self.artifact_prefix));
        f.extend(opt("artifactError", &self.artifact_error));
        f.extend(self.started_ms.map(|v| ("startedMs", v.to_string())));
        f.extend(self.ended_ms.map(|v| ("endedMs", v.to_string())));
        f
    }

    fn from_fields(mut m: HashMap<String, String>) -> Option<Self> {
        let id = m.remove("id")?;
        let num = |v: Option<String>| v.and_then(|v| v.parse().ok());
        Some(Self {
            id,
            team: m.remove("team").unwrap_or_default(),
            pool: m.remove("pool").unwrap_or_default(),
            engine: m.remove("engine").unwrap_or_default(),
            protocol: m.remove("protocol").unwrap_or_default(),
            state: m.remove("state").unwrap_or_default(),
            pod: m.remove("pod"),
            client: m.remove("client"),
            name: m.remove("name"),
            video: m.remove("video").and_then(|v| v.parse().ok()),
            created_ms: num(m.remove("createdMs")).unwrap_or_default(),
            started_ms: num(m.remove("startedMs")),
            ended_ms: num(m.remove("endedMs")),
            error: m.remove("error"),
            artifacts: m
                .remove("artifacts")
                .and_then(|v| serde_json::from_str(&v).ok())
                .unwrap_or_default(),
            artifact_prefix: m.remove("artifactPrefix"),
            artifact_error: m.remove("artifactError"),
        })
    }
}

/// A pool's counts and how long its queue has been waiting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PoolDemand {
    pub counts: PoolCounts,
    /// When the longest-waiting client joined the queue.
    pub oldest_waiter_ms: Option<u64>,
    /// Sessions announced with [`Store::expect_sessions`] that have not started yet.
    pub expected: u64,
}

/// A team's word that it is about to open sessions.
#[derive(Debug, Clone, Copy)]
pub struct Notice<'a> {
    pub team: &'a str,
    /// Names the notice within the team; must not contain `|`.
    pub id: &'a str,
    pub sessions: u64,
    pub ttl_ms: u64,
    /// Most sessions all of the team's notices may count for, in this pool and `other_pools`.
    pub team_cap: u64,
    /// Most sessions the notices of all teams may count for in this pool.
    pub pool_cap: u64,
    pub other_pools: &'a [&'a str],
}

/// Counts the operator sizes a pool from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolCounts {
    pub ready: u64,
    pub leased: u64,
    pub queued: u64,
}

/// The longest error a session record keeps.
const MAX_ERROR_CHARS: usize = 500;

fn cut(error: &str) -> String {
    error.chars().take(MAX_ERROR_CHARS).collect()
}

// Reserve one of a team's session slots; 0 = unlimited.
const RESERVE_TEAM: &str = r#"
local max = tonumber(ARGV[1])
local n = tonumber(redis.call('GET', KEYS[1]) or '0')
if max > 0 and n >= max then return 0 end
redis.call('INCR', KEYS[1])
return 1
"#;

const RELEASE_TEAM: &str = r#"
local n = tonumber(redis.call('GET', KEYS[1]) or '0')
if n > 0 then redis.call('DECR', KEYS[1]) end
return 1
"#;

// KEYS: queue, ready, leased. ARGV: waiter, session, now, waiter key prefix, pod key prefix, stale
// ms, waiter ttl ms.
// Oldest live waiter first; a stale ready pod is dropped, never handed out. A waiter further back
// may claim too, but only when there is a live pod for everyone ahead of it as well: nobody is
// overtaken, and a burst of clients does not drain the ready set one poll at a time. Only the first
// 50 may, so that one claim never checks more than 50 live pods while Redis waits for it.
// Waiting refreshes the waiter's liveness key, so a poll is one round trip.
const CLAIM: &str = r#"
local queue, ready, leased = KEYS[1], KEYS[2], KEYS[3]
local waiter, session, now = ARGV[1], ARGV[2], tonumber(ARGV[3])
local wprefix, pprefix, stale = ARGV[4], ARGV[5], tonumber(ARGV[6])
local function wait(rank)
  redis.call('SET', wprefix .. waiter, 1, 'PX', ARGV[7])
  return {0, rank}
end
local function live(pod)
  local key = pprefix .. pod
  local r = redis.call('HMGET', key, 'state', 'heartbeatMs')
  if r[1] == 'ready' and now - tonumber(r[2] or '0') <= stale then return true end
  -- Missed heartbeats: out of the ready set until a heartbeat brings it back.
  if r[1] == 'ready' then redis.call('HSET', key, 'state', 'stale') end
  return false
end
for _, w in ipairs(redis.call('ZRANGE', queue, 0, 49)) do
  if w == waiter or redis.call('EXISTS', wprefix .. w) == 1 then break end
  redis.call('ZREM', queue, w)
end
local rank = redis.call('ZRANK', queue, waiter)
if rank == false then return {-1, 0} end
if rank > 0 then
  if rank >= 50 or redis.call('SCARD', ready) <= rank then return wait(rank) end
  local enough = 0
  for _, pod in ipairs(redis.call('SMEMBERS', ready)) do
    if live(pod) then enough = enough + 1 else redis.call('SREM', ready, pod) end
    if enough > rank then break end
  end
  if enough <= rank then return wait(rank) end
end
while true do
  local pod = redis.call('SPOP', ready)
  if not pod then return wait(rank) end
  if live(pod) then
    redis.call('HSET', pprefix .. pod, 'state', 'leased', 'session', session, 'leasedMs', now)
    redis.call('SADD', leased, pod)
    redis.call('ZREM', queue, waiter)
    return {1, pod}
  end
end
"#;

// KEYS: expected, the other pools' expected. ARGV: now, ttl ms, sessions, team prefix, notice prefix, team cap, pool cap.
// Replaces the team's notice of that name. Members are `team|notice|n`, scored by when they run
// out; the pool cap bounds how many there are, and so the loop.
const EXPECT: &str = r#"
local now, ttl, team, notice = tonumber(ARGV[1]), tonumber(ARGV[2]), ARGV[4], ARGV[5]
redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', now)
local all, mine = 0, 0
for _, m in ipairs(redis.call('ZRANGE', KEYS[1], 0, -1)) do
  if string.sub(m, 1, #notice) == notice then
    redis.call('ZREM', KEYS[1], m)
  else
    all = all + 1
    if string.sub(m, 1, #team) == team then mine = mine + 1 end
  end
end
for k = 2, #KEYS do
  for _, m in ipairs(redis.call('ZRANGEBYSCORE', KEYS[k], '(' .. ARGV[1], '+inf')) do
    if string.sub(m, 1, #team) == team then mine = mine + 1 end
  end
end
local add = math.min(tonumber(ARGV[3]), tonumber(ARGV[6]) - mine, tonumber(ARGV[7]) - all)
if add <= 0 then return 0 end
for i = 1, add do redis.call('ZADD', KEYS[1], now + ttl, notice .. i) end
if redis.call('PTTL', KEYS[1]) < ttl then redis.call('PEXPIRE', KEYS[1], ttl) end
return add
"#;

// KEYS: expected. ARGV: now, team prefix. Takes one off the team's notices, the oldest first.
const ARRIVED: &str = r#"
if redis.call('EXISTS', KEYS[1]) == 0 then return 0 end
redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', ARGV[1])
for _, m in ipairs(redis.call('ZRANGE', KEYS[1], 0, -1)) do
  if string.sub(m, 1, #ARGV[2]) == ARGV[2] then
    return redis.call('ZREM', KEYS[1], m)
  end
end
return 0
"#;

// KEYS: session, team active counter. ARGV: state, ended ms, error ('' for none).
// Ends a session once: only a queued/running/finishing session changes, and only then does its
// team get the slot back. Every path that ends a session goes through here.
const END_SESSION: &str = r#"
local cur = redis.call('HGET', KEYS[1], 'state')
if cur ~= 'queued' and cur ~= 'running' and cur ~= 'finishing' then return 0 end
redis.call('HSET', KEYS[1], 'state', ARGV[1], 'endedMs', ARGV[2])
if ARGV[3] ~= '' then redis.call('HSET', KEYS[1], 'error', ARGV[3]) end
local n = tonumber(redis.call('GET', KEYS[2]) or '0')
if n > 0 then redis.call('DECR', KEYS[2]) end
return 1
"#;

// KEYS: session. Only a session that waits can start: one that was stopped meanwhile has ended, and
// its slot is free.
const START_SESSION: &str = r#"
if redis.call('HGET', KEYS[1], 'state') ~= 'queued' then return 0 end
redis.call('HSET', KEYS[1], 'state', ARGV[1], 'startedMs', ARGV[2])
if ARGV[3] ~= '' then redis.call('HSET', KEYS[1], 'upstream', ARGV[3]) end
return 1
"#;

// KEYS: ready, pod. Takes an idle pod out of service only if it is still idle.
const RETIRE_READY: &str = r#"
if redis.call('SREM', KEYS[1], ARGV[1]) == 1 then
  redis.call('HSET', KEYS[2], 'state', 'retiring')
  redis.call('EXPIRE', KEYS[2], 600)
  return 1
end
return 0
"#;

#[derive(Clone)]
pub struct Store {
    conn: ConnectionManager,
    keys: Keys,
}

impl Store {
    pub async fn connect(url: &str, prefix: &str) -> Result<Self> {
        let client = redis::Client::open(url).context("invalid Redis URL")?;
        // Generous timeouts: a busy node can stall Redis for a moment, and a failed claim is
        // worse than a slow one.
        let config = redis::aio::ConnectionManagerConfig::new()
            .set_response_timeout(Some(std::time::Duration::from_secs(10)))
            .set_connection_timeout(Some(std::time::Duration::from_secs(10)));
        let conn = ConnectionManager::new_with_config(client, config)
            .await
            .context("cannot connect to Redis")?;
        Ok(Self {
            conn,
            keys: Keys::new(prefix),
        })
    }

    pub fn keys(&self) -> &Keys {
        &self.keys
    }

    pub(crate) fn c(&self) -> ConnectionManager {
        self.conn.clone()
    }

    pub async fn ping(&self) -> Result<()> {
        let _: String = redis::cmd("PING").query_async(&mut self.c()).await?;
        Ok(())
    }

    // ---- telemetry ----

    /// The farm's anonymous id, made the first time anything asks for it.
    pub async fn farm_id(&self) -> Result<String> {
        let key = self.keys.k("farm-id");
        let mut bytes = [0u8; 16];
        rand::Rng::fill_bytes(&mut rand::rng(), &mut bytes);
        let fresh = hex::encode(bytes);
        let _: bool = self.c().set_nx(&key, &fresh).await?;
        let id: Option<String> = self.c().get(&key).await?;
        Ok(id.unwrap_or(fresh))
    }

    /// How many teams have keys.
    pub async fn team_count(&self) -> Result<u64> {
        let teams: Vec<String> = self.c().hvals(self.keys.api_keys()).await?;
        Ok(teams
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len() as u64)
    }

    // ---- pools (written by the operator) ----

    pub async fn publish_pools(&self, pools: &[PoolInfo]) -> Result<()> {
        let json = serde_json::to_string(pools)?;
        let _: () = self.c().set(self.keys.pools(), json).await?;
        Ok(())
    }

    pub async fn pools(&self) -> Result<Vec<PoolInfo>> {
        let json: Option<String> = self.c().get(self.keys.pools()).await?;
        Ok(match json {
            Some(j) => serde_json::from_str(&j).context("bad pool list in Redis")?,
            None => Vec::new(),
        })
    }

    pub async fn pool_counts(&self, pool: &str) -> Result<PoolCounts> {
        let (ready, leased, queued): (u64, u64, u64) = redis::pipe()
            .scard(self.keys.ready(pool))
            .scard(self.keys.leased(pool))
            .zcard(self.keys.queue(pool))
            .query_async(&mut self.c())
            .await?;
        Ok(PoolCounts {
            ready,
            leased,
            queued,
        })
    }

    /// Counts and longest wait of many pools, in the order given, in one round trip.
    pub async fn pool_demands(&self, pools: &[&str]) -> Result<Vec<PoolDemand>> {
        if pools.is_empty() {
            return Ok(Vec::new());
        }
        let now = now_ms();
        let mut pipe = redis::pipe();
        for pool in pools {
            pipe.scard(self.keys.ready(pool))
                .scard(self.keys.leased(pool))
                .zcard(self.keys.queue(pool))
                .zrange_withscores(self.keys.queue(pool), 0, 0)
                .zcount(self.keys.expected(pool), now, "+inf");
        }
        // One flat reply per command; read them back five at a time.
        let replies: Vec<redis::Value> = pipe.query_async(&mut self.c()).await?;
        let mut replies = replies.into_iter();
        let mut out = Vec::with_capacity(pools.len());
        while let (Some(ready), Some(leased), Some(queued), Some(oldest), Some(expected)) = (
            replies.next(),
            replies.next(),
            replies.next(),
            replies.next(),
            replies.next(),
        ) {
            let oldest: Vec<(String, f64)> = redis::from_redis_value(oldest)?;
            out.push(PoolDemand {
                counts: PoolCounts {
                    ready: redis::from_redis_value(ready)?,
                    leased: redis::from_redis_value(leased)?,
                    queued: redis::from_redis_value(queued)?,
                },
                oldest_waiter_ms: oldest.first().map(|(_, score)| *score as u64),
                expected: redis::from_redis_value(expected)?,
            });
        }
        Ok(out)
    }

    pub async fn ready_pods(&self, pool: &str) -> Result<Vec<String>> {
        Ok(self.c().smembers(self.keys.ready(pool)).await?)
    }

    pub async fn leased_pods(&self, pool: &str) -> Result<Vec<String>> {
        Ok(self.c().smembers(self.keys.leased(pool)).await?)
    }

    /// Takes an idle pod out of the ready set. False if a client claimed it first.
    pub async fn retire_ready(&self, pool: &str, pod: &str) -> Result<bool> {
        let n: i64 = Script::new(RETIRE_READY)
            .key(self.keys.ready(pool))
            .key(self.keys.pod(pod))
            .arg(pod)
            .invoke_async(&mut self.c())
            .await?;
        Ok(n == 1)
    }

    /// Forgets a pod that no longer exists.
    /// Forgets a pod that no longer exists. A session it was serving can never finish on its
    /// own, so it is marked failed and its team gets the slot back. Returns that session.
    pub async fn forget_pod(&self, pool: &str, pod: &str) -> Result<Option<String>> {
        let orphan = self.pod(pod).await?.and_then(|p| p.session);
        if let Some(id) = &orphan {
            self.end_session(
                id,
                SessionState::Failed,
                Some("the browser or device went away during the session"),
            )
            .await?;
        }
        let _: () = redis::pipe()
            .srem(self.keys.ready(pool), pod)
            .srem(self.keys.leased(pool), pod)
            .del(self.keys.pod(pod))
            .query_async(&mut self.c())
            .await?;
        Ok(orphan)
    }

    // ---- teams and keys (written by the operator) ----

    /// Replaces the whole key table at once.
    pub async fn replace_api_keys(&self, hashes: &HashMap<String, String>) -> Result<()> {
        let tmp = format!("{}:next", self.keys.api_keys());
        let mut pipe = redis::pipe();
        pipe.atomic().del(&tmp);
        if !hashes.is_empty() {
            pipe.hset_multiple(&tmp, &hashes.iter().collect::<Vec<_>>());
            pipe.rename(&tmp, self.keys.api_keys());
        } else {
            pipe.del(self.keys.api_keys());
        }
        let _: () = pipe.query_async(&mut self.c()).await?;
        Ok(())
    }

    pub async fn team_for_key_hash(&self, hash: &str) -> Result<Option<String>> {
        Ok(self.c().hget(self.keys.api_keys(), hash).await?)
    }

    pub async fn set_team_limit(&self, team: &str, max_sessions: u32) -> Result<()> {
        let _: () = self
            .c()
            .hset(self.keys.team(team), "maxSessions", max_sessions)
            .await?;
        Ok(())
    }

    /// 0 means no limit.
    pub async fn team_limit(&self, team: &str) -> Result<u32> {
        let v: Option<u32> = self.c().hget(self.keys.team(team), "maxSessions").await?;
        Ok(v.unwrap_or(0))
    }

    pub async fn team_active(&self, team: &str) -> Result<u64> {
        let v: Option<u64> = self.c().get(self.keys.team_active(team)).await?;
        Ok(v.unwrap_or(0))
    }

    pub async fn reserve_team_slot(&self, team: &str) -> Result<bool> {
        let max = self.team_limit(team).await?;
        let ok: i64 = Script::new(RESERVE_TEAM)
            .key(self.keys.team_active(team))
            .arg(max)
            .invoke_async(&mut self.c())
            .await?;
        Ok(ok == 1)
    }

    pub async fn release_team_slot(&self, team: &str) -> Result<()> {
        let _: i64 = Script::new(RELEASE_TEAM)
            .key(self.keys.team_active(team))
            .invoke_async(&mut self.c())
            .await?;
        Ok(())
    }

    // ---- queue and claim (gateway) ----

    /// Puts a session of the team in the queue. If the team announced it, it counts there from now
    /// on and no longer as expected: both change in one step, so nobody sees it twice.
    pub async fn enqueue(&self, pool: &str, team: &str, waiter: &str) -> Result<()> {
        let _: () = redis::pipe()
            .atomic()
            .cmd("ZADD")
            .arg(self.keys.queue(pool))
            .arg("NX")
            .arg(now_ms())
            .arg(waiter)
            .ignore()
            .cmd("SET")
            .arg(self.keys.waiter(waiter))
            .arg(1)
            .arg("PX")
            .arg(WAITER_TTL_MS)
            .ignore()
            .cmd("EVAL")
            .arg(ARRIVED)
            .arg(1)
            .arg(self.keys.expected(pool))
            .arg(now_ms())
            .arg(format!("{team}|"))
            .ignore()
            .query_async(&mut self.c())
            .await?;
        Ok(())
    }

    /// Keeps a team's notice that sessions are coming, so that the operator can have pods ready.
    /// It reserves nothing. A notice with the same `id` replaces the earlier one, and one for no
    /// sessions withdraws it. Returns how many sessions it counts for, after the caps.
    pub async fn expect_sessions(&self, pool: &str, n: &Notice<'_>) -> Result<u64> {
        let team = format!("{}|", n.team);
        let script = Script::new(EXPECT);
        let mut call = script.key(self.keys.expected(pool));
        for other in n.other_pools {
            call.key(self.keys.expected(other));
        }
        Ok(call
            .arg(now_ms())
            .arg(n.ttl_ms)
            .arg(n.sessions)
            .arg(&team)
            .arg(format!("{team}{}|", n.id))
            .arg(n.team_cap)
            .arg(n.pool_cap)
            .invoke_async(&mut self.c())
            .await?)
    }

    pub async fn leave_queue(&self, pool: &str, waiter: &str) -> Result<()> {
        let _: () = redis::pipe()
            .zrem(self.keys.queue(pool), waiter)
            .del(self.keys.waiter(waiter))
            .query_async(&mut self.c())
            .await?;
        Ok(())
    }

    /// Tries to hand the waiter a ready pod. The waiter must be enqueued first. While it waits,
    /// each call keeps its place in the queue for another [`WAITER_TTL_MS`].
    pub async fn claim(&self, pool: &str, waiter: &str, session: &str) -> Result<Claim> {
        let (code, value): (i64, redis::Value) = Script::new(CLAIM)
            .key(self.keys.queue(pool))
            .key(self.keys.ready(pool))
            .key(self.keys.leased(pool))
            .arg(waiter)
            .arg(session)
            .arg(now_ms())
            .arg(self.keys.waiter(""))
            .arg(self.keys.pod(""))
            .arg(POD_STALE_MS)
            .arg(WAITER_TTL_MS)
            .invoke_async(&mut self.c())
            .await?;
        match code {
            1 => Ok(Claim::Pod(redis::from_redis_value(value)?)),
            0 => Ok(Claim::Waiting {
                position: redis::from_redis_value(value)?,
            }),
            _ => anyhow::bail!("lost our place in the queue"),
        }
    }

    // ---- pods (node) ----

    pub async fn register_pod(&self, pod: &PodInfo) -> Result<()> {
        let key = self.keys.pod(&pod.name);
        let _: () = redis::pipe()
            .atomic()
            .del(&key)
            .hset_multiple(
                &key,
                &[
                    ("name", pod.name.as_str()),
                    ("pool", pod.pool.as_str()),
                    ("addr", pod.addr.as_str()),
                    ("token", pod.token.as_str()),
                    ("state", "ready"),
                    ("heartbeatMs", &now_ms().to_string()),
                ],
            )
            .sadd(self.keys.ready(&pod.pool), &pod.name)
            .query_async(&mut self.c())
            .await?;
        Ok(())
    }

    /// Refreshes a pod's heartbeat. False if Redis no longer knows the pod (it was restarted
    /// and lost its state); the pod should then register again.
    pub async fn heartbeat_pod(&self, pod: &str) -> Result<bool> {
        let known: i64 = redis::Script::new(
            "if redis.call('EXISTS', KEYS[1]) == 0 then return 0 end \
             redis.call('HSET', KEYS[1], 'heartbeatMs', ARGV[1]) \
             if redis.call('HGET', KEYS[1], 'state') == 'stale' then \
               redis.call('HSET', KEYS[1], 'state', 'ready') \
               redis.call('SADD', ARGV[2] .. 'pool:' .. redis.call('HGET', KEYS[1], 'pool') .. ':ready', ARGV[3]) \
             end return 1",
        )
        .key(self.keys.pod(pod))
        .arg(now_ms())
        .arg(self.keys.prefix())
        .arg(pod)
        .invoke_async(&mut self.c())
        .await?;
        Ok(known == 1)
    }

    pub async fn pod(&self, pod: &str) -> Result<Option<PodInfo>> {
        let m: HashMap<String, String> = self.c().hgetall(self.keys.pod(pod)).await?;
        if m.is_empty() {
            return Ok(None);
        }
        let get = |k: &str| m.get(k).cloned().unwrap_or_default();
        Ok(Some(PodInfo {
            name: get("name"),
            pool: get("pool"),
            addr: get("addr"),
            token: get("token"),
            state: get("state"),
            session: m.get("session").cloned(),
            heartbeat_ms: get("heartbeatMs").parse().unwrap_or_default(),
        }))
    }

    /// Marks a pod finished: it served its session and is about to exit.
    pub async fn finish_pod(&self, pool: &str, pod: &str) -> Result<()> {
        let _: () = redis::pipe()
            .srem(self.keys.leased(pool), pod)
            .srem(self.keys.ready(pool), pod)
            .hset(self.keys.pod(pod), "state", "done")
            .expire(self.keys.pod(pod), 600)
            .query_async(&mut self.c())
            .await?;
        Ok(())
    }

    // ---- web UI sign-ins ----

    /// Starts a UI sign-in for a team; returns the cookie value.
    pub async fn create_ui_session(&self, team: &str, ttl_secs: u64) -> Result<String> {
        let id = crate::auth::random_token(32);
        let _: () = self
            .c()
            .set_ex(self.keys.ui_session(&id), team, ttl_secs)
            .await?;
        Ok(id)
    }

    pub async fn ui_session_team(&self, id: &str) -> Result<Option<String>> {
        Ok(self.c().get(self.keys.ui_session(id)).await?)
    }

    pub async fn delete_ui_session(&self, id: &str) -> Result<()> {
        let _: () = self.c().del(self.keys.ui_session(id)).await?;
        Ok(())
    }

    // ---- sessions ----

    pub async fn save_session(&self, s: &SessionRecord) -> Result<()> {
        let key = self.keys.session(&s.id);
        let _: () = redis::pipe()
            .hset_multiple(&key, &s.to_fields())
            .expire(&key, SESSION_RETENTION_SECS as i64)
            .zadd(self.keys.team_sessions(&s.team), &s.id, s.created_ms)
            .zrembyscore(
                self.keys.team_sessions(&s.team),
                0,
                now_ms().saturating_sub(SESSION_RETENTION_SECS * 1000),
            )
            .query_async(&mut self.c())
            .await?;
        Ok(())
    }

    pub async fn update_session(&self, id: &str, fields: &[(&str, String)]) -> Result<()> {
        let _: () = self
            .c()
            .hset_multiple(self.keys.session(id), fields)
            .await?;
        Ok(())
    }

    pub async fn set_session_state(&self, id: &str, state: SessionState) -> Result<()> {
        self.update_session(id, &[("state", state.as_str().to_string())])
            .await
    }

    /// Marks a queued session as running. `upstream` is a device session's id at Appium. False if
    /// the session has ended meanwhile.
    pub async fn start_session(&self, id: &str, upstream: Option<&str>) -> Result<bool> {
        let n: i64 = Script::new(START_SESSION)
            .key(self.keys.session(id))
            .arg(SessionState::Running.as_str())
            .arg(now_ms())
            .arg(upstream.unwrap_or_default())
            .invoke_async(&mut self.c())
            .await?;
        Ok(n == 1)
    }

    /// Ends a session and frees its team's slot, once. False if it had already ended.
    pub async fn end_session(
        &self,
        id: &str,
        state: SessionState,
        error: Option<&str>,
    ) -> Result<bool> {
        let Some(team) = self.session_team(id).await? else {
            return Ok(false);
        };
        let n: i64 = Script::new(END_SESSION)
            .key(self.keys.session(id))
            .key(self.keys.team_active(&team))
            .arg(state.as_str())
            .arg(now_ms())
            .arg(cut(error.unwrap_or_default()))
            .invoke_async(&mut self.c())
            .await?;
        Ok(n == 1)
    }

    /// Notes on a session, running or ended, that some of its files were lost.
    pub async fn set_artifact_error(&self, id: &str, error: &str) -> Result<()> {
        if self.session_team(id).await?.is_none() {
            return Ok(());
        }
        self.update_session(id, &[("artifactError", cut(error))])
            .await
    }

    async fn session_team(&self, id: &str) -> Result<Option<String>> {
        Ok(self.c().hget(self.keys.session(id), "team").await?)
    }

    pub async fn session(&self, id: &str) -> Result<Option<SessionRecord>> {
        let m: HashMap<String, String> = self.c().hgetall(self.keys.session(id)).await?;
        Ok(SessionRecord::from_fields(m))
    }

    /// Newest first.
    pub async fn team_sessions(&self, team: &str, limit: isize) -> Result<Vec<SessionRecord>> {
        self.team_sessions_page(team, 0, limit).await
    }

    /// `count` of the team's sessions, newest first, skipping the `offset` newest.
    pub async fn team_sessions_page(
        &self,
        team: &str,
        offset: isize,
        count: isize,
    ) -> Result<Vec<SessionRecord>> {
        let key = self.keys.team_sessions(team);
        let cutoff = now_ms().saturating_sub(SESSION_RETENTION_SECS * 1000);
        let (ids,): (Vec<String>,) = redis::pipe()
            .zrembyscore(&key, 0, cutoff)
            .ignore()
            .zrevrange(&key, offset, offset + count - 1)
            .query_async(&mut self.c())
            .await?;
        let keys: Vec<String> = ids.iter().map(|id| self.keys.session(id)).collect();
        let hashes = self.hashes(&keys).await?;
        Ok(hashes
            .into_iter()
            .filter_map(SessionRecord::from_fields)
            .collect())
    }

    /// Many hashes in one round trip, in the order given; a missing key is an empty map.
    pub(crate) async fn hashes(&self, keys: &[String]) -> Result<Vec<HashMap<String, String>>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut pipe = redis::pipe();
        for key in keys {
            pipe.hgetall(key);
        }
        Ok(pipe.query_async(&mut self.c()).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_share_one_prefix() {
        let k = Keys::new("hearth");
        assert_eq!(k.ready("c64"), "hearth:pool:c64:ready");
        assert_eq!(k.waiter(""), "hearth:waiter:");
        assert_eq!(Keys::new("").pod("p"), "pod:p");
    }

    #[test]
    fn session_record_round_trips_through_a_hash() {
        let s = SessionRecord {
            id: "s1".into(),
            team: "t".into(),
            pool: "c64".into(),
            engine: "chromium".into(),
            protocol: "playwright".into(),
            state: "running".into(),
            pod: Some("pod-1".into()),
            name: Some("checkout works".into()),
            video: Some(Video::Off),
            created_ms: 5,
            started_ms: Some(6),
            artifacts: vec!["video.mp4".into()],
            ..Default::default()
        };
        let m = s
            .to_fields()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        assert_eq!(SessionRecord::from_fields(m).unwrap(), s);
    }
}
