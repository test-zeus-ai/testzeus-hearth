//! Mobile sessions: Appium W3C sessions on devices that agents report.
//!
//! The gateway claims a device, asks its agent to prepare it (install the app, start recording),
//! opens the Appium session with the device's own capabilities, and proxies every command. When
//! the session ends it hands the device back to the agent, which resets it.

pub mod agent_api;
pub mod control;

use axum::Json;
use axum::body::Bytes;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use hearth_core::devices::{APP_REF_PREFIX, DeviceInfo, Heartbeat, choose_device_pool};
use hearth_core::model::SessionState;
use hearth_core::store::{SessionRecord, now_ms};
use hearth_core::w3c::{Target, new_session_body, strip_farm_capabilities};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::allocate::{Client, Want, allocate};
use crate::auth::Team;
use crate::error::ApiError;
use crate::webdriver::{w3c_error, w3c_from};

pub use control::control;

/// Where the gateway sends W3C commands for a device: through its agent, which forwards them to
/// the device's Appium on localhost. The gateway never dials an address an agent reports for Appium.
pub fn appium_base(d: &DeviceInfo) -> String {
    format!(
        "{}/devices/{}/appium",
        d.agent_url.trim_end_matches('/'),
        d.id
    )
}

/// Device capabilities a client may not set: they point at host resources.
/// Capabilities a client may never set: they point at host resources, make the device fetch
/// from a URL, run host binaries, or reach other machines. Matched on the name without the
/// `appium:` prefix, case-insensitively.
const FORBIDDEN: [&str; 30] = [
    "app",
    "otherapps",
    "udid",
    "webdriveragenturl",
    "wdalocalport",
    "mjpegserverport",
    "systemport",
    "deriveddatapath",
    "chromedriverport",
    "chromedriverexecutable",
    "chromedriverexecutabledir",
    "chromedriverchromemappingfile",
    "avd",
    "avdargs",
    "avdlaunchtimeout",
    "remoteadbhost",
    "adbhost",
    "adbport",
    "adbexectimeout",
    "keystorepath",
    "keystorepassword",
    "keyalias",
    "keypassword",
    "prebuiltwdapath",
    "usepreinstalledwda",
    "useprebuiltwda",
    "agentpath",
    "bootstrappath",
    "xcodeconfigfile",
    "options",
];

fn forbidden(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    let bare = lower.strip_prefix("appium:").unwrap_or(&lower);
    FORBIDDEN.iter().any(|f| f.eq_ignore_ascii_case(bare))
}

/// Builds the capabilities sent to Appium: the client's, minus anything the farm owns or that
/// could reach outside the device, plus the device's own and then what `prepare` returned (the
/// freshest, e.g. the iOS udid after a reset).
pub fn appium_capabilities(
    client: &Map<String, Value>,
    prepared: &Map<String, Value>,
    device: &Map<String, Value>,
) -> Map<String, Value> {
    let mut caps = client.clone();
    strip_farm_capabilities(&mut caps);
    // Flatten `appium:options` so nested keys get the same checks.
    if let Some(Value::Object(nested)) = caps.remove("appium:options") {
        for (k, v) in nested {
            caps.entry(format!("appium:{k}")).or_insert(v);
        }
    }
    caps.retain(|k, _| !forbidden(k));
    for (k, v) in device.iter().chain(prepared.iter()) {
        caps.insert(k.clone(), v.clone());
    }
    caps
}

/// Appium commands a client may not run: they install, push or pull files, or run shell
/// commands on the device host.
pub fn blocked_command(rest: Option<&str>, body: &[u8]) -> Option<&'static str> {
    let rest = rest.unwrap_or_default();
    let device_ops = [
        "appium/device/install_app",
        "appium/device/push_file",
        "appium/device/pull_file",
        "appium/device/pull_folder",
        "appium/app/install",
    ];
    if device_ops.iter().any(|op| rest.starts_with(op)) {
        return Some(
            "installing apps or moving files is not allowed; upload apps with POST /api/apps",
        );
    }
    if rest.starts_with("execute/") {
        let script = serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|v| v["script"].as_str().map(|s| s.to_ascii_lowercase()))
            .unwrap_or_default();
        // Compare without whitespace: Appium accepts "mobile:shell" and "mobile:  shell" too.
        let script: String = script.chars().filter(|c| !c.is_whitespace()).collect();
        let blocked = [
            "mobile: installapp",
            "mobile: installmultipleapks",
            "mobile: shell",
            "mobile: pushfile",
            "mobile: pullfile",
            "mobile: pullfolder",
            "mobile: execemuconsolecommand",
            "mobile: startlogsbroadcast",
            "mobile: installcertificate",
            "mobile: injectemulatorcameraimage",
        ];
        if blocked
            .iter()
            .any(|b| script.starts_with(&b.replace(' ', "")))
        {
            return Some("this mobile: command is not allowed on the farm");
        }
    }
    None
}

/// A W3C command path must be plain segments: no dot segments, queries or escapes.
pub fn safe_rest(rest: Option<&str>) -> bool {
    rest.is_none_or(|r| {
        !r.contains(['?', '#', '\\', '%']) && !r.split('/').any(|s| s == ".." || s == ".")
    })
}

pub async fn new_session(
    state: &AppState,
    team: &Team,
    target: Target,
    caps: &Map<String, Value>,
    client: Client,
) -> Response {
    match open(state, team, target, caps, client).await {
        Ok(r) => r,
        Err(e) => w3c_from(e, "session not created"),
    }
}

fn err(status: StatusCode, code: &'static str, msg: impl Into<String>) -> ApiError {
    ApiError::new(status, code, msg)
}

async fn open(
    state: &AppState,
    team: &Team,
    target: Target,
    caps: &Map<String, Value>,
    client: Client,
) -> Result<Response, ApiError> {
    let Target::Device {
        platform,
        pool,
        os_version,
        device_name,
        app,
    } = target
    else {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "not_device",
            "not a device session",
        ));
    };
    let app = resolve_app(state, team, app.as_deref()).await?;
    let pools = state.store.device_pools().await?;
    let pool = choose_device_pool(
        &pools,
        platform.as_str(),
        pool.as_deref(),
        device_name.as_deref(),
        os_version.as_deref(),
    )
    .map_err(|m| err(StatusCode::NOT_FOUND, "no_pool", m))?
    .clone();
    let want = Want {
        pool: &pool.name,
        kind: platform.as_str(),
        queue_timeout_secs: pool.queue_timeout_secs,
    };
    let got = allocate(
        &state.store,
        &state.metrics,
        &want,
        &team.0,
        "appium",
        client,
    )
    .await?;
    let id = got.session.id.clone();
    // Visible to the idle reaper from now on, so nothing below can leave the device stranded.
    state.store.touch_device_session(&id).await?;
    let Some(device) = state.store.device(&got.pod.name).await? else {
        state
            .store
            .end_session(&id, SessionState::Failed, Some("the device went away"))
            .await?;
        return Err(err(
            StatusCode::SERVICE_UNAVAILABLE,
            "device_gone",
            "the device went away; try again",
        ));
    };
    tracing::info!(session = %id, device = %device.id, pool = %pool.name, waited_ms = got.waited.as_millis() as u64, "device allocated");
    // Starting runs in its own task: if the client hangs up while the app installs, the start
    // still completes or cleans up, instead of leaving the device leased forever.
    let (st, caps, pool_name) = (state.clone(), caps.clone(), pool.name.clone());
    let task = tokio::spawn(async move {
        match start(&st, &id, &device, &caps, app).await {
            Ok(resp) => {
                st.metrics.started(&pool_name);
                Ok(resp)
            }
            Err(e) => {
                tracing::warn!(session = %id, error = %e.message, "device session did not start");
                st.metrics.rejected(&pool_name, "device_error");
                if st.store.take_device_session(&id).await.unwrap_or(false) {
                    let _ = finish(&st, &id, &device, Some(&e.message)).await;
                }
                Err(e)
            }
        }
    });
    task.await
        .map_err(|e| anyhow::anyhow!("device start task failed: {e}"))?
}

/// `hearth:app:<sha256>` → the app's record. Arbitrary URLs are refused: a device must never be
/// made to fetch from a URL a client chose.
async fn resolve_app(
    state: &AppState,
    team: &Team,
    app: Option<&str>,
) -> Result<Option<Value>, ApiError> {
    let Some(app) = app else { return Ok(None) };
    let Some(sha) = app.strip_prefix(APP_REF_PREFIX) else {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "app_not_uploaded",
            "upload the app first (POST /api/apps or `hearth app upload`) and pass its hearth:app:<sha256> reference",
        ));
    };
    match state.store.app(&team.0, sha).await? {
        Some(a) => Ok(Some(json!({"sha256": a.sha256, "name": a.name}))),
        None => Err(err(
            StatusCode::NOT_FOUND,
            "app_not_found",
            format!("no app {app} for your team"),
        )),
    }
}

async fn agent_post(
    state: &AppState,
    d: &DeviceInfo,
    action: &str,
    body: Value,
) -> Result<reqwest::Response, ApiError> {
    let url = format!(
        "{}/devices/{}/{action}",
        d.agent_url.trim_end_matches('/'),
        d.id
    );
    state
        .http
        .post(url)
        .bearer_auth(&d.agent_token)
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            err(StatusCode::BAD_GATEWAY, "agent_unreachable", {
                tracing::warn!(error = %e, "agent unreachable");
                "the device's agent did not answer; try again".to_string()
            })
        })
}

async fn start(
    state: &AppState,
    id: &str,
    d: &DeviceInfo,
    caps: &Map<String, Value>,
    app: Option<Value>,
) -> Result<Response, ApiError> {
    let resp = agent_post(state, d, "prepare", json!({"session": id, "app": app})).await?;
    if !resp.status().is_success() {
        let msg = resp.text().await.unwrap_or_default();
        tracing::warn!(device = %d.id, answer = %msg.chars().take(500).collect::<String>(), "prepare failed");
        let hint = if msg.contains("install") {
            ": the app could not be installed"
        } else {
            ""
        };
        return Err(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "prepare_failed",
            format!("the device could not be prepared{hint}"),
        ));
    }
    let prepared: Value = resp.json().await.unwrap_or_default();
    let prepared = prepared
        .get("caps")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let caps = appium_capabilities(caps, &prepared, &d.caps);
    let resp = state
        .http
        .post(format!("{}/session", appium_base(d)))
        .bearer_auth(&d.agent_token)
        .timeout(std::time::Duration::from_secs(600))
        .json(&new_session_body(caps))
        .send()
        .await
        .map_err(|e| {
            err(StatusCode::BAD_GATEWAY, "appium_unreachable", {
                tracing::warn!(error = %e, "appium unreachable");
                "the device did not answer; try again".to_string()
            })
        })?;
    let status = resp.status();
    let mut value: Value = resp.json().await.unwrap_or_default();
    let Some(upstream) = value["value"]["sessionId"]
        .as_str()
        .map(str::to_string)
        .filter(|_| status.is_success())
    else {
        let msg = value["value"]["message"]
            .as_str()
            .unwrap_or("Appium refused the session")
            .to_string();
        return Err(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "appium_refused",
            msg,
        ));
    };
    state
        .store
        .update_session(
            id,
            &[
                ("upstream", upstream),
                ("state", SessionState::Running.as_str().into()),
                ("startedMs", now_ms().to_string()),
            ],
        )
        .await?;
    state.store.touch_device_session(id).await?;
    value["value"]["sessionId"] = json!(id);
    Ok((StatusCode::OK, Json(value)).into_response())
}

async fn upstream_of(state: &AppState, s: &SessionRecord) -> Option<(DeviceInfo, String)> {
    // Read side by side: this runs on every Appium command.
    let (device, upstream) = futures::try_join!(
        state.store.device(s.pod.as_deref()?),
        state.store.session_field(&s.id, "upstream"),
    )
    .ok()?;
    Some((device?, upstream?))
}

/// A command for a running device session.
pub async fn command(
    state: &AppState,
    s: &SessionRecord,
    method: Method,
    rest: Option<&str>,
    body: Bytes,
) -> Response {
    if s.state != "running" {
        return w3c_error(
            StatusCode::NOT_FOUND,
            "invalid session id",
            "this session has ended",
        );
    }
    let Some((device, upstream)) = upstream_of(state, s).await else {
        return w3c_error(
            StatusCode::NOT_FOUND,
            "invalid session id",
            "this session has ended",
        );
    };
    if !safe_rest(rest) {
        return w3c_error(
            StatusCode::BAD_REQUEST,
            "invalid argument",
            "bad command path",
        );
    }
    if let Some(why) = blocked_command(rest, &body) {
        return w3c_error(StatusCode::FORBIDDEN, "unsupported operation", why);
    }
    let _ = state.store.touch_device_session(&s.id).await;
    let ends = method == Method::DELETE && rest.is_none();
    let path = match rest {
        Some(r) => format!("/session/{upstream}/{r}"),
        None => format!("/session/{upstream}"),
    };
    let req = state
        .http
        .request(method, format!("{}{path}", appium_base(&device)))
        .bearer_auth(&device.agent_token)
        .timeout(std::time::Duration::from_secs(600))
        .header("content-type", "application/json")
        .body(body);
    let resp = match req.send().await {
        Ok(r) => crate::webdriver::relay(r).await,
        Err(e) => w3c_error(StatusCode::BAD_GATEWAY, "unknown error", &{
            tracing::warn!(error = %e, "appium unreachable");
            "the device did not answer; try again".to_string()
        }),
    };
    if ends
        && state
            .store
            .take_device_session(&s.id)
            .await
            .unwrap_or(false)
    {
        let _ = finish(state, &s.id, &device, None).await;
    }
    resp
}

/// Ends a device session from outside (Stop button, idle timeout).
pub async fn end(state: &AppState, s: &SessionRecord, error: Option<&str>) -> Result<(), ApiError> {
    if !state.store.take_device_session(&s.id).await? {
        return Ok(());
    }
    let device = match s.pod.as_deref() {
        Some(p) => state.store.device(p).await?,
        None => None,
    };
    let Some(device) = device else {
        // No device to give back; still end the session and free the slot.
        state
            .store
            .end_session(
                &s.id,
                SessionState::Failed,
                error.or(Some("the device went away")),
            )
            .await?;
        return Ok(());
    };
    let upstream = state
        .store
        .session_field(&s.id, "upstream")
        .await?
        .unwrap_or_default();
    let _ = state
        .http
        .delete(format!("{}/session/{upstream}", appium_base(&device)))
        .bearer_auth(&device.agent_token)
        .timeout(std::time::Duration::from_secs(120))
        .send()
        .await;
    finish(state, &s.id, &device, error).await
}

/// Gives the device back and records the outcome. Artifacts arrive later from the agent.
async fn finish(
    state: &AppState,
    id: &str,
    d: &DeviceInfo,
    error: Option<&str>,
) -> Result<(), ApiError> {
    let _ = agent_post(state, d, "release", json!({"session": id})).await;
    state.store.release_device(&d.pool, &d.id).await?;
    let st = if error.is_some() {
        SessionState::Failed
    } else {
        SessionState::Done
    };
    state.store.end_session(id, st, error).await?;
    tracing::info!(session = %id, device = %d.id, state = st.as_str(), "device session finished");
    Ok(())
}

/// How long a gateway may take to end a device session (Appium's delete is allowed 120 s) before
/// a heartbeat decides that gateway stopped half way and finishes the job.
const ENDING_STALE_MS: u64 = 10 * 60 * 1000;

/// What to do about a session an agent reports its device busy with.
#[derive(Debug, PartialEq, Eq)]
enum Held {
    /// The session is live (or being ended right now): leave it alone.
    Keep,
    /// The farm already ended it; the agent missed the release.
    Release,
    /// A gateway took it to end it and stopped half way: end it, then release.
    EndThenRelease,
}

fn held(session_state: Option<&str>, ending_since: Option<u64>, now: u64) -> Held {
    match session_state {
        None | Some("done" | "failed") => Held::Release,
        Some(_) => match ending_since {
            Some(t) if now.saturating_sub(t) > ENDING_STALE_MS => Held::EndThenRelease,
            _ => Held::Keep,
        },
    }
}

/// Sessions an agent still holds that the farm has ended, for its heartbeat reply. Without this a
/// lost release call (a network blip, a gateway restart mid-way) leaves the device busy for good:
/// still recording, never uploading, never reset, its slot (and KVM node) out of the pool.
pub async fn release_orders(state: &AppState, hb: &Heartbeat) -> Result<Vec<Value>, ApiError> {
    let mut orders = Vec::new();
    for d in &hb.devices {
        let Some(id) = d.session.as_deref().filter(|s| !s.is_empty()) else {
            continue;
        };
        if d.state != "busy" {
            continue;
        }
        let rec = state.store.session(id).await?;
        let ending = state.store.device_session_ending_since(id).await?;
        match held(rec.as_ref().map(|r| r.state.as_str()), ending, now_ms()) {
            Held::Keep => continue,
            Held::Release => {}
            Held::EndThenRelease => {
                tracing::warn!(session = %id, device = %d.id, "a gateway stopped while ending this session; ending it");
                state.store.release_device(&d.pool, &d.id).await?;
                state
                    .store
                    .end_session(
                        id,
                        SessionState::Failed,
                        Some("the farm restarted while ending the session"),
                    )
                    .await?;
            }
        }
        tracing::warn!(session = %id, device = %d.id, "agent still holds an ended session; telling it to release");
        orders.push(json!({"device": d.id, "session": id}));
    }
    Ok(orders)
}

/// The device's live view from its agent.
pub async fn stream(
    state: &AppState,
    s: &SessionRecord,
    frame: bool,
) -> Result<reqwest::Response, ApiError> {
    let d = state
        .store
        .device(s.pod.as_deref().unwrap_or_default())
        .await?
        .ok_or_else(|| {
            err(
                StatusCode::CONFLICT,
                "not_running",
                "this session has ended",
            )
        })?;
    state
        .http
        .get(format!(
            "{}/devices/{}/stream{}",
            d.agent_url.trim_end_matches('/'),
            d.id,
            if frame { "?frame=1" } else { "" }
        ))
        .bearer_auth(&d.agent_token)
        .send()
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "agent unreachable");
            err(
                StatusCode::BAD_GATEWAY,
                "agent_unreachable",
                "the device's agent did not answer",
            )
        })
}

/// Ends device sessions that went quiet. Every gateway runs it; `take_device_session` makes sure
/// only one acts on a session.
pub async fn reaper(state: AppState) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        tick.tick().await;
        if let Err(e) = reap_once(&state).await {
            tracing::warn!(error = %e.message, "device idle check failed");
        }
    }
}

/// Sessions left waiting by a gateway that died mid-queue: fail them and free their slot.
async fn reap_abandoned(state: &AppState) -> Result<(), ApiError> {
    // Longer than any pool's queue timeout (capped at 15 minutes) plus a margin.
    const ABANDONED_MS: u64 = 20 * 60 * 1000;
    for id in state
        .store
        .waiting_since(now_ms().saturating_sub(ABANDONED_MS))
        .await?
    {
        if !state.store.unmark_waiting(&id).await? {
            continue;
        }
        if let Some(s) = state.store.session(&id).await?
            && s.state == "queued"
        {
            state.store.leave_queue(&s.pool, &id).await?;
            state
                .store
                .end_session(
                    &id,
                    SessionState::Failed,
                    Some("the request was abandoned while waiting"),
                )
                .await?;
            tracing::warn!(session = %id, "failed an abandoned queued session");
        }
    }
    Ok(())
}

async fn reap_once(state: &AppState) -> Result<(), ApiError> {
    reap_abandoned(state).await?;
    crate::hosts::forget_unused_pools(state).await?;
    for p in state.store.device_pools().await? {
        let gone = state
            .store
            .sweep_silent_devices(&p.name, hearth_core::store::POD_STALE_MS)
            .await?;
        if gone > 0 {
            tracing::warn!(pool = %p.name, devices = gone, "devices stopped reporting; not offered until they do");
        }
    }
    let pools = state.store.device_pools().await?;
    let shortest = pools
        .iter()
        .map(|p| p.idle_timeout_secs)
        .min()
        .unwrap_or(300);
    for id in state
        .store
        .idle_device_sessions(now_ms().saturating_sub(shortest * 1000))
        .await?
    {
        let Some(s) = state.store.session(&id).await? else {
            state.store.take_device_session(&id).await?;
            continue;
        };
        let timeout = pools
            .iter()
            .find(|p| p.name == s.pool)
            .map_or(300, |p| p.idle_timeout_secs);
        let idle_since = state.store.device_session_touched(&id).await?.unwrap_or(0);
        if now_ms().saturating_sub(idle_since) >= timeout * 1000 {
            tracing::info!(session = %id, "device session idle; ending it");
            end(state, &s, Some("ended after no command for too long")).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ended_or_unknown_sessions_are_released() {
        assert_eq!(held(None, None, 0), Held::Release);
        assert_eq!(held(Some("done"), None, 0), Held::Release);
        assert_eq!(held(Some("failed"), Some(1), 0), Held::Release);
    }

    #[test]
    fn live_sessions_and_endings_in_progress_are_kept() {
        let now = 100 * 60 * 1000;
        assert_eq!(held(Some("running"), None, now), Held::Keep);
        assert_eq!(held(Some("queued"), None, now), Held::Keep);
        assert_eq!(held(Some("running"), Some(now - 60_000), now), Held::Keep);
    }

    #[test]
    fn an_ending_abandoned_half_way_is_finished() {
        let now = 100 * 60 * 1000;
        assert_eq!(
            held(Some("running"), Some(now - ENDING_STALE_MS - 1), now),
            Held::EndThenRelease
        );
    }

    #[test]
    fn bare_and_prefixed_app_keys_are_both_dropped() {
        let client = json!({"app": "hearth:app:abc", "appium:app": "http://169.254.169.254/x.apk", "APPIUM:OTHERAPPS": "[]", "appium:chromedriverExecutable": "/bin/sh"});
        let caps = appium_capabilities(client.as_object().unwrap(), &Map::new(), &Map::new());
        assert!(caps.is_empty(), "{caps:?}");
    }

    #[test]
    fn host_reaching_commands_are_blocked() {
        assert!(blocked_command(Some("appium/device/install_app"), b"{}").is_some());
        assert!(
            blocked_command(
                Some("execute/sync"),
                br#"{"script":" Mobile: Shell","args":[]}"#
            )
            .is_some()
        );
        assert!(
            blocked_command(Some("execute/sync"), br#"{"script":"mobile: pressKey"}"#).is_none()
        );
        assert!(blocked_command(Some("element/1/click"), b"{}").is_none());
        assert!(!safe_rest(Some("../../stop")));
        assert!(!safe_rest(Some("url%3fx")));
        assert!(safe_rest(Some("element/abc/click")));
    }

    #[test]
    fn device_caps_win_and_farm_keys_are_dropped() {
        let client = json!({
            "platformName": "iOS",
            "appium:udid": "attacker-chosen",
            "appium:app": "hearth:app:abc",
            "appium:options": {"wdaLocalPort": 1, "noReset": true},
            "hearth:options": {"pool": "ipad"}
        });
        let prepared = json!({"appium:bundleId": "com.example.app"});
        let device = json!({"appium:udid": "SIM-1", "appium:wdaLocalPort": 8101});
        let caps = appium_capabilities(
            client.as_object().unwrap(),
            prepared.as_object().unwrap(),
            device.as_object().unwrap(),
        );
        assert_eq!(caps["appium:udid"], "SIM-1");
        assert_eq!(caps["appium:wdaLocalPort"], 8101);
        assert_eq!(caps["appium:bundleId"], "com.example.app");
        assert!(caps.get("appium:app").is_none());
        assert!(caps.get("hearth:options").is_none());
        assert!(caps.get("appium:options").is_none());
        assert_eq!(caps["appium:noReset"], true);
    }
}
