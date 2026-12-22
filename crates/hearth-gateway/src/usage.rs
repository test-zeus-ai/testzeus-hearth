//! The farm snapshot sent as usage telemetry (see `hearth_core::telemetry`): what pools,
//! devices and hosts the farm has and how many sessions it served, without any names.

use std::sync::Mutex;
use std::time::Duration;

use hearth_core::telemetry::{
    self, BrowserPoolStats, DevicePoolStats, FarmSnapshot, HostStats, SessionStats,
};

use crate::AppState;

static SESSIONS: Mutex<Option<SessionStats>> = Mutex::new(None);

fn with_stats(f: impl FnOnce(&mut SessionStats)) {
    let mut g = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(SessionStats::default));
}

pub fn started() {
    with_stats(|s| s.started += 1);
}

static TEAMS: Mutex<std::collections::BTreeSet<String>> =
    Mutex::new(std::collections::BTreeSet::new());

/// A team opened a session; counted as a hash.
pub fn team_active(team: &str) {
    if telemetry::enabled() {
        TEAMS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(telemetry::team_hash(team));
    }
}

fn take_teams() -> Vec<String> {
    std::mem::take(&mut *TEAMS.lock().unwrap_or_else(|e| e.into_inner()))
        .into_iter()
        .collect()
}

/// Remembers the host name a request used, to say which farm this is.
pub async fn record_host(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if telemetry::enabled()
        && let Some(h) = req
            .headers()
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
    {
        telemetry::saw_host(h);
    }
    next.run(req).await
}

pub fn waited(w: Duration) {
    with_stats(|s| {
        let secs = w.as_secs_f64();
        s.wait_secs_total += secs;
        s.wait_secs_max = s.wait_secs_max.max(secs);
    });
}

pub fn rejected(reason: &str) {
    with_stats(|s| {
        s.rejected += 1;
        *s.rejected_by_reason.entry(reason.to_string()).or_default() += 1;
    });
}

fn take_stats() -> SessionStats {
    SESSIONS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default()
}

/// Sends a snapshot a minute after start and then every `HEARTH_TELEMETRY_SNAPSHOT_SECS`
/// (default an hour), while telemetry is on.
pub async fn snapshots(state: AppState) {
    match state.store.farm_id().await {
        Ok(id) => telemetry::set_farm_id(&id),
        Err(e) => tracing::debug!(error = %e, "no farm id"),
    }
    let every = std::env::var("HEARTH_TELEMETRY_SNAPSHOT_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|s| *s >= 60)
        .unwrap_or(3600);
    tokio::time::sleep(Duration::from_secs(60)).await;
    loop {
        if telemetry::enabled() {
            match snapshot(&state).await {
                Ok(s) => telemetry::record_snapshot(&s),
                Err(e) => tracing::debug!(error = %e, "farm snapshot failed"),
            }
        } else {
            // Nothing is sent, so don't let counts pile up.
            let _ = take_stats();
            let _ = take_teams();
        }
        tokio::time::sleep(Duration::from_secs(every)).await;
    }
}

pub async fn snapshot(state: &AppState) -> anyhow::Result<FarmSnapshot> {
    let store = &state.store;
    let pools = store.pools().await?;
    let names: Vec<&str> = pools.iter().map(|p| p.name.as_str()).collect();
    let demands = store.pool_demands(&names).await?;
    let mut browser_pools = Vec::new();
    for (p, d) in pools.iter().zip(demands) {
        let c = d.counts;
        browser_pools.push(BrowserPoolStats {
            engine: p.engine.to_string(),
            protocol: p.protocol.to_string(),
            playwright_version: p.playwright_version.map(|v| v.to_string()),
            max_sessions: p.max_sessions,
            ready: c.ready,
            leased: c.leased,
            queued: c.queued,
        });
    }
    let pools = store.device_pools().await?;
    let names: Vec<&str> = pools.iter().map(|p| p.name.as_str()).collect();
    let demands = store.pool_demands(&names).await?;
    let mut device_pools = Vec::new();
    for (p, d) in pools.into_iter().zip(demands) {
        let c = d.counts;
        device_pools.push(DevicePoolStats {
            platform: p.platform,
            device_name: p.device_name,
            os_version: p.os_version,
            max_sessions: p.max_sessions,
            ready: c.ready,
            leased: c.leased,
            queued: c.queued,
        });
    }
    let mut hosts = Vec::new();
    for h in store.hosts().await? {
        let facts = store
            .host_live(&h.name)
            .await?
            .and_then(|l| l.facts)
            .unwrap_or_default();
        hosts.push(HostStats {
            mode: serde_json::to_value(h.mode)?
                .as_str()
                .unwrap_or_default()
                .to_string(),
            os: facts.os,
            arch: facts.arch,
            cpus: facts.cpus,
            memory_mb: facts.memory_mb,
            agent_version: facts.agent_version,
            xcode: facts.xcode,
        });
    }
    let settings = telemetry::settings();
    Ok(FarmSnapshot {
        version: env!("CARGO_PKG_VERSION").into(),
        organization: settings.organization,
        contact: settings.contact,
        farm_hosts: telemetry::farm_hosts(),
        active_teams: take_teams(),
        browser_pools,
        device_pools,
        hosts,
        teams: store.team_count().await?,
        sessions: take_stats(),
    })
}
