//! Host management for admins: add a Mac (or any machine with emulators) with a one-time join
//! command, choose what it runs, drain it, remove it. Hosts listed under `agents:` in the chart
//! show up too, read-only, once their agent reports.

use std::collections::HashMap;
use std::time::Duration;

use axum::Json;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use hearth_core::devices::DeviceInfo;
use hearth_core::hosts::{
    HostFacts, HostLive, HostMode, HostRecord, PlanEntry, PoolSpec, check_plan, valid_name,
};
use hearth_core::model::SessionState;
use hearth_core::store::{POD_STALE_MS, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::AppState;
use crate::auth::Team;
use crate::error::ApiError;

/// A team allowed to manage hosts (`admin: true` on its `Team`).
pub struct Admin;

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let team = Team::from_request_parts(parts, state).await?;
        if state.store.is_admin(&team.0).await? {
            Ok(Admin)
        } else {
            Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "not_admin",
                "managing hosts needs an admin team's key (set `admin: true` on the team)",
            ))
        }
    }
}

/// Where a host is in its life, for people.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HostStatus {
    /// Created; waiting for someone to run the join command.
    Waiting,
    Online,
    /// Its agent stopped reporting.
    Offline,
    /// No new sessions; some still running.
    Draining,
    /// Draining and nothing running: safe to switch off.
    Drained,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    id: String,
    pool: String,
    platform: String,
    device_name: String,
    os_version: String,
    state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<String>,
}

impl From<DeviceInfo> for DeviceView {
    fn from(d: DeviceInfo) -> Self {
        Self {
            session: d.session.filter(|_| d.state == "leased"),
            id: d.id,
            pool: d.pool,
            platform: d.platform,
            device_name: d.device_name,
            os_version: d.os_version,
            state: d.state,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    name: String,
    /// `farm`: added from the UI or CLI. `config`: listed under `agents:` in the chart.
    source: &'static str,
    status: HostStatus,
    mode: HostMode,
    plan: Vec<PlanEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    joined_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    join_expires_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_seen_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_url: Option<String>,
    /// Whether the farm could call the agent back last time it tried.
    #[serde(skip_serializing_if = "Option::is_none")]
    reachable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reach_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    facts: Option<HostFacts>,
    /// Most devices this host should run, from its cores and memory.
    #[serde(skip_serializing_if = "Option::is_none")]
    capacity: Option<u32>,
    devices: Vec<DeviceView>,
    busy: usize,
}

async fn view(
    state: &AppState,
    name: &str,
    rec: Option<HostRecord>,
    live: Option<HostLive>,
) -> Result<HostView, ApiError> {
    let mut devices = Vec::new();
    for id in state.store.host_device_ids(name).await? {
        if let Some(d) = state.store.device(&id).await? {
            devices.push(DeviceView::from(d));
        }
    }
    devices.sort_by(|a, b| a.id.cmp(&b.id));
    let busy = devices.iter().filter(|d| d.state == "leased").count();
    let online = live
        .as_ref()
        .is_some_and(|l| now_ms().saturating_sub(l.heartbeat_ms) < POD_STALE_MS);
    let mode = rec.as_ref().map(|r| r.mode).unwrap_or_default();
    let status = match (&rec, online, mode) {
        (Some(r), false, _) if r.joined_ms.is_none() => HostStatus::Waiting,
        (_, false, _) => HostStatus::Offline,
        (_, true, HostMode::Draining) if busy > 0 => HostStatus::Draining,
        (_, true, HostMode::Draining) => HostStatus::Drained,
        (_, true, HostMode::Active) => HostStatus::Online,
    };
    let facts = live.as_ref().and_then(|l| l.facts.clone());
    Ok(HostView {
        name: name.to_string(),
        source: if rec.is_some() { "farm" } else { "config" },
        status,
        mode,
        plan: rec.as_ref().map(|r| r.plan.clone()).unwrap_or_default(),
        created_ms: rec.as_ref().map(|r| r.created_ms),
        joined_ms: rec.as_ref().and_then(|r| r.joined_ms),
        join_expires_ms: rec
            .as_ref()
            .and_then(|r| r.join_expires_ms)
            .filter(|t| *t > now_ms()),
        last_seen_ms: live.as_ref().map(|l| l.heartbeat_ms),
        agent_url: live.as_ref().map(|l| l.agent_url.clone()),
        reachable: live.as_ref().and_then(|l| l.reachable),
        reach_error: live.as_ref().and_then(|l| l.reach_error.clone()),
        capacity: facts.as_ref().map(HostFacts::capacity),
        facts,
        devices,
        busy,
    })
}

async fn record(state: &AppState, name: &str) -> Result<HostRecord, ApiError> {
    state
        .store
        .host(name)
        .await?
        .ok_or_else(|| ApiError::not_found("host"))
}

/// `GET /api/hosts`.
pub async fn list(
    State(state): State<AppState>,
    _admin: Admin,
) -> Result<Json<Vec<HostView>>, ApiError> {
    let records: HashMap<String, HostRecord> = state
        .store
        .hosts()
        .await?
        .into_iter()
        .map(|r| (r.name.clone(), r))
        .collect();
    let mut names: Vec<String> = records.keys().cloned().collect();
    for n in state.store.live_host_names().await? {
        // In-cluster emulator pods report as `cluster-<pod>`; they are not hosts people manage.
        if !names.contains(&n) && !n.starts_with("cluster-") {
            names.push(n);
        }
    }
    names.sort();
    let mut out = Vec::with_capacity(names.len());
    for n in names {
        let live = state.store.host_live(&n).await?;
        out.push(view(&state, &n, records.get(&n).cloned(), live).await?);
    }
    Ok(Json(out))
}

/// `GET /api/hosts/{name}`.
pub async fn get_one(
    State(state): State<AppState>,
    _admin: Admin,
    Path(name): Path<String>,
) -> Result<Json<HostView>, ApiError> {
    let rec = state.store.host(&name).await?;
    let live = state.store.host_live(&name).await?;
    if rec.is_none() && live.is_none() {
        return Err(ApiError::not_found("host"));
    }
    Ok(Json(view(&state, &name, rec, live).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewHost {
    name: String,
    /// Copy the plan of this host: "another Mac like mac-1".
    #[serde(default)]
    like: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinCode {
    host: String,
    join_code: String,
    expires_ms: u64,
}

/// `POST /api/hosts {name, like?}`: creates a host and returns its one-time join code.
pub async fn create(
    State(state): State<AppState>,
    _admin: Admin,
    Json(body): Json<NewHost>,
) -> Result<Response, ApiError> {
    if !valid_name(&body.name) || body.name.starts_with("cluster") {
        return Err(bad(
            "bad_name",
            "host names are 1-48 lowercase letters, digits and dashes, like mac-mini-3",
        ));
    }
    if state.store.host_live(&body.name).await?.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "host_exists",
            format!(
                "an agent already reports as {:?}; pick another name",
                body.name
            ),
        ));
    }
    let plan = match &body.like {
        Some(other) => record(&state, other).await?.plan,
        None => Vec::new(),
    };
    let rec = HostRecord {
        name: body.name.clone(),
        plan,
        created_ms: now_ms(),
        ..Default::default()
    };
    if !state.store.create_host(&rec).await? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "host_exists",
            format!("there is already a host named {:?}", body.name),
        ));
    }
    let (code, expires) = state.store.new_join_code(&body.name).await?;
    tracing::info!(host = %body.name, "host created");
    Ok((
        StatusCode::CREATED,
        Json(JoinCode {
            host: body.name,
            join_code: code,
            expires_ms: expires,
        }),
    )
        .into_response())
}

/// `POST /api/hosts/{name}/join-code`: a fresh code, to (re)connect the machine. The old agent
/// keeps working until the new one joins.
pub async fn join_code(
    State(state): State<AppState>,
    _admin: Admin,
    Path(name): Path<String>,
) -> Result<Json<JoinCode>, ApiError> {
    record(&state, &name).await?;
    let (code, expires) = state.store.new_join_code(&name).await?;
    Ok(Json(JoinCode {
        host: name,
        join_code: code,
        expires_ms: expires,
    }))
}

/// One line of a plan as people write it: an existing pool, or a device to make a pool for.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanLine {
    #[serde(default)]
    pool: Option<String>,
    #[serde(default)]
    platform: Option<String>,
    #[serde(default)]
    device_type: Option<String>,
    #[serde(default)]
    runtime: Option<String>,
    #[serde(default)]
    avd: Option<String>,
    count: u16,
}

#[derive(Debug, Deserialize)]
pub struct PlanBody {
    devices: Vec<PlanLine>,
}

/// Turns plan lines into entries, creating pools for devices that have none yet.
fn resolve(
    lines: &[PlanLine],
    pools: &mut HashMap<String, PoolSpec>,
    fixed: &[String],
) -> Result<(Vec<PlanEntry>, Vec<PoolSpec>), ApiError> {
    let mut entries: Vec<PlanEntry> = Vec::new();
    let mut created = Vec::new();
    for l in lines {
        let pool = match (&l.pool, &l.platform) {
            (Some(p), None) => {
                if !pools.contains_key(p) {
                    let hint = if fixed.contains(p) {
                        "it is a DevicePool from the chart; hosts in the farm use pools made here"
                    } else {
                        "name a pool made here, or give platform with deviceType and runtime (iOS) or avd (Android)"
                    };
                    return Err(bad("unknown_pool", format!("no pool {p:?}: {hint}")));
                }
                p.clone()
            }
            (name, Some(platform)) => {
                let spec = PoolSpec {
                    name: String::new(),
                    platform: platform.to_ascii_lowercase(),
                    device_type: l.device_type.clone().filter(|s| !s.is_empty()),
                    runtime: l.runtime.clone().filter(|s| !s.is_empty()),
                    avd: l.avd.clone().filter(|s| !s.is_empty()),
                };
                match spec.platform.as_str() {
                    "ios" if spec.device_type.is_none() || spec.runtime.is_none() => {
                        return Err(bad("bad_plan", "iOS devices need deviceType and runtime"));
                    }
                    "android" if spec.avd.is_none() => {
                        return Err(bad("bad_plan", "Android devices need avd"));
                    }
                    "ios" | "android" => {}
                    other => {
                        return Err(bad("bad_plan", format!("unknown platform {other:?}")));
                    }
                }
                let name = name.clone().unwrap_or_else(|| spec.suggested_name());
                if !valid_name(&name) || fixed.contains(&name) {
                    return Err(bad(
                        "bad_pool_name",
                        format!("{name:?} cannot be used as a pool name here"),
                    ));
                }
                let spec = PoolSpec { name, ..spec };
                match pools.get(&spec.name) {
                    Some(existing) if *existing != spec => {
                        return Err(bad(
                            "pool_mismatch",
                            format!(
                                "pool {:?} already holds different devices; give this one another name",
                                spec.name
                            ),
                        ));
                    }
                    Some(_) => {}
                    None => {
                        pools.insert(spec.name.clone(), spec.clone());
                        created.push(spec.clone());
                    }
                }
                spec.name
            }
            (None, None) => {
                return Err(bad("bad_plan", "each line needs pool, or platform"));
            }
        };
        match entries.iter_mut().find(|e| e.pool == pool) {
            Some(e) => e.count = e.count.saturating_add(l.count),
            None => entries.push(PlanEntry {
                pool,
                count: l.count,
            }),
        }
    }
    Ok((entries, created))
}

/// `PUT /api/hosts/{name}/plan {devices: [...]}`: what the host runs. The agent creates and
/// removes devices to match within a few seconds; busy devices finish their session first.
pub async fn set_plan(
    State(state): State<AppState>,
    _admin: Admin,
    Path(name): Path<String>,
    Json(body): Json<PlanBody>,
) -> Result<Json<HostView>, ApiError> {
    let mut rec = record(&state, &name).await?;
    let mut pools = state.store.managed_pools().await?;
    let fixed: Vec<String> = {
        let configured = state.store.configured_device_pools().await?;
        let browsers = state.store.pools().await?;
        configured
            .into_iter()
            .map(|p| p.name)
            .chain(browsers.into_iter().map(|p| p.name))
            .filter(|n| !pools.contains_key(n))
            .collect()
    };
    let (entries, created) = resolve(&body.devices, &mut pools, &fixed)?;
    let live = state.store.host_live(&name).await?;
    check_plan(
        &entries,
        &pools,
        live.as_ref().and_then(|l| l.facts.as_ref()),
    )
    .map_err(|m| bad("plan_does_not_fit", m))?;
    for spec in &created {
        state.store.save_managed_pool(spec).await?;
    }
    rec.plan = entries;
    state.store.save_host(&rec).await?;
    forget_unused_pools(&state).await?;
    tracing::info!(host = %name, plan = ?rec.plan, "host plan changed");
    Ok(Json(view(&state, &name, Some(rec), live).await?))
}

/// Pools made from the farm that no host plans and no device still serves are removed. Runs
/// after plan changes and from the reaper, so a pool goes once its last device has left.
pub async fn forget_unused_pools(state: &AppState) -> Result<(), ApiError> {
    let hosts = state.store.hosts().await?;
    for name in state.store.managed_pools().await?.into_keys() {
        let planned = hosts.iter().any(|h| h.plan.iter().any(|e| e.pool == name));
        if planned {
            continue;
        }
        let c = state.store.pool_counts(&name).await?;
        let mut serving = c.ready + c.leased > 0;
        for h in &hosts {
            for id in state.store.host_device_ids(&h.name).await? {
                if state
                    .store
                    .device(&id)
                    .await?
                    .is_some_and(|d| d.pool == name)
                {
                    serving = true;
                }
            }
        }
        if !serving {
            state.store.delete_managed_pool(&name).await?;
        }
    }
    Ok(())
}

async fn set_mode(state: &AppState, name: &str, mode: HostMode) -> Result<HostView, ApiError> {
    let mut rec = record(state, name).await?;
    rec.mode = mode;
    state.store.save_host(&rec).await?;
    tracing::info!(host = %name, ?mode, "host mode changed");
    let live = state.store.host_live(name).await?;
    view(state, name, Some(rec), live).await
}

/// `POST /api/hosts/{name}/drain`.
pub async fn drain(
    State(state): State<AppState>,
    _admin: Admin,
    Path(name): Path<String>,
) -> Result<Json<HostView>, ApiError> {
    Ok(Json(set_mode(&state, &name, HostMode::Draining).await?))
}

/// `POST /api/hosts/{name}/resume`.
pub async fn resume(
    State(state): State<AppState>,
    _admin: Admin,
    Path(name): Path<String>,
) -> Result<Json<HostView>, ApiError> {
    Ok(Json(set_mode(&state, &name, HostMode::Active).await?))
}

/// `DELETE /api/hosts/{name}`: forgets the host and revokes its token. Sessions still running on
/// it are stopped (drain first to let them finish).
pub async fn remove(
    State(state): State<AppState>,
    _admin: Admin,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    record(&state, &name).await?;
    let stopped = state.store.remove_host(&name).await?;
    for s in &stopped {
        if state.store.take_device_session(s).await? {
            state
                .store
                .end_session(
                    s,
                    SessionState::Failed,
                    Some("the host was removed from the farm"),
                )
                .await?;
        }
    }
    forget_unused_pools(&state).await?;
    tracing::info!(host = %name, stopped = stopped.len(), "host removed");
    Ok(Json(json!({ "removed": name, "stoppedSessions": stopped.len() })).into_response())
}

#[derive(Deserialize)]
pub struct JoinBody {
    code: String,
}

/// `POST /internal/agent/join {code}`: the agent trades a join code for its token. The code is
/// the credential; it works once and for an hour.
pub async fn join(
    State(state): State<AppState>,
    Json(body): Json<JoinBody>,
) -> Result<Response, ApiError> {
    if !body.code.starts_with(hearth_core::hosts::JOIN_CODE_PREFIX) || body.code.len() > 100 {
        return Err(bad_code());
    }
    match state.store.join_host(&body.code).await? {
        Some((host, token)) => {
            tracing::info!(host = %host, "host joined");
            Ok(Json(json!({ "host": host, "token": token })).into_response())
        }
        None => Err(bad_code()),
    }
}

fn bad_code() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "bad_join_code",
        "this join code is unknown, already used or expired; make a new one with Hosts → Reconnect or `hearth hosts join-code <host>`",
    )
}

fn bad(code: &'static str, message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, code, message)
}

/// How often the gateway checks that it can call an agent back.
const REACH_EVERY_MS: u64 = 30_000;

/// Checks now and then that the gateway can call the agent, so a Mac that reports in but cannot
/// be reached (firewall, wrong advertised URL) shows up as such instead of failing sessions.
pub fn maybe_check_reach(state: &AppState, host: &str, agent_url: &str, live: Option<&HostLive>) {
    if live.is_some_and(|l| {
        now_ms().saturating_sub(l.checked_ms) < REACH_EVERY_MS && l.agent_url == agent_url
    }) {
        return;
    }
    let (state, host, url) = (
        state.clone(),
        host.to_string(),
        format!("{}/healthz", agent_url.trim_end_matches('/')),
    );
    tokio::spawn(async move {
        let res = state
            .http
            .get(&url)
            .timeout(Duration::from_secs(3))
            .send()
            .await;
        let err = match res {
            Ok(r) if r.status().is_success() => None,
            Ok(r) => Some(format!("{url} answered {}", r.status())),
            Err(e) => Some(format!(
                "the farm cannot reach {url}: {}",
                if e.is_timeout() {
                    "timed out".to_string()
                } else if e.is_connect() {
                    "connection refused or no route".to_string()
                } else {
                    e.to_string()
                }
            )),
        };
        if let Err(e) = state.store.record_host_reach(&host, err.as_deref()).await {
            tracing::warn!(host, error = %e, "recording reachability");
        }
    });
}

/// Pool shortage: the oldest waiter in a pool's queue, if one has waited a while.
pub async fn oldest_wait_secs(state: &AppState, pool: &str) -> Result<Option<u64>, ApiError> {
    Ok(state
        .store
        .oldest_waiter_ms(pool)
        .await?
        .map(|t| now_ms().saturating_sub(t) / 1000))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ios(count: u16) -> PlanLine {
        PlanLine {
            pool: None,
            platform: Some("ios".into()),
            device_type: Some("iPhone 17".into()),
            runtime: Some("iOS 27.2".into()),
            avd: None,
            count,
        }
    }

    #[test]
    fn a_device_line_makes_a_pool_once_and_counts_add_up() {
        let mut pools = HashMap::new();
        let (entries, created) = resolve(&[ios(2), ios(1)], &mut pools, &[]).unwrap();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].name, "iphone-17-ios-27-2");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].count, 3);
        // Naming the pool works afterwards, and creates nothing.
        let by_name = PlanLine {
            pool: Some("iphone-17-ios-27-2".into()),
            platform: None,
            device_type: None,
            runtime: None,
            avd: None,
            count: 1,
        };
        let (_, created) = resolve(&[by_name], &mut pools, &[]).unwrap();
        assert!(created.is_empty());
    }

    #[test]
    fn bad_lines_explain_themselves() {
        let mut pools = HashMap::new();
        let mut l = ios(1);
        l.runtime = None;
        assert_eq!(resolve(&[l], &mut pools, &[]).unwrap_err().code, "bad_plan");
        let chart = PlanLine {
            pool: Some("pixel8".into()),
            platform: None,
            device_type: None,
            runtime: None,
            avd: None,
            count: 1,
        };
        let e = resolve(&[chart], &mut pools, &["pixel8".into()]).unwrap_err();
        assert!(e.message.contains("chart"), "{}", e.message);
        // Same name, different device.
        resolve(&[ios(1)], &mut pools, &[]).unwrap();
        let mut other = ios(1);
        other.pool = Some("iphone-17-ios-27-2".into());
        other.device_type = Some("iPhone 17 Pro".into());
        assert_eq!(
            resolve(&[other], &mut pools, &[]).unwrap_err().code,
            "pool_mismatch"
        );
    }
}
