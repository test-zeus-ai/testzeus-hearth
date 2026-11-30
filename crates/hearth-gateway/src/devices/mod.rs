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
use hearth_core::devices::{APP_REF_PREFIX, DeviceInfo, choose_device_pool};
use hearth_core::model::SessionState;
use hearth_core::store::{SessionRecord, now_ms};
use hearth_core::w3c::{Target, new_session_body, strip_farm_capabilities};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::allocate::{Want, allocate};
use crate::auth::Team;
use crate::error::ApiError;
use crate::webdriver::{w3c_error, w3c_from};

pub use control::control;

/// Device capabilities a client may not set: they point at host resources.
const DEVICE_OWNED: [&str; 8] = [
    "appium:udid",
    "appium:webDriverAgentUrl",
    "appium:wdaLocalPort",
    "appium:mjpegServerPort",
    "appium:systemPort",
    "appium:derivedDataPath",
    "appium:chromedriverPort",
    "appium:avd",
];

/// Builds the capabilities sent to Appium: the client's, minus what the farm owns, plus what the
/// agent returned and the device's own (which win).
pub fn appium_capabilities(
    client: &Map<String, Value>,
    prepared: &Map<String, Value>,
    device: &Map<String, Value>,
) -> Map<String, Value> {
    let mut caps = client.clone();
    strip_farm_capabilities(&mut caps);
    caps.retain(|k, _| !DEVICE_OWNED.contains(&k.as_str()));
    if caps
        .get("appium:app")
        .and_then(Value::as_str)
        .is_some_and(|a| a.starts_with(APP_REF_PREFIX))
    {
        caps.remove("appium:app");
    }
    if let Some(Value::Object(nested)) = caps.get_mut("appium:options") {
        nested.retain(|k, _| !DEVICE_OWNED.contains(&format!("appium:{k}").as_str()) && k != "app");
    }
    for (k, v) in prepared.iter().chain(device.iter()) {
        caps.insert(k.clone(), v.clone());
    }
    caps
}

pub async fn new_session(
    state: &AppState,
    team: &Team,
    target: Target,
    caps: &Map<String, Value>,
    client: Option<String>,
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
    client: Option<String>,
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
    let device = state
        .store
        .device(&got.pod.name)
        .await?
        .ok_or_else(|| anyhow::anyhow!("claimed device has no record"))?;
    tracing::info!(session = %id, device = %device.id, pool = %pool.name, waited_ms = got.waited.as_millis() as u64, "device allocated");
    match start(state, &id, &device, caps, app).await {
        Ok(resp) => {
            state.metrics.started(&pool.name);
            Ok(resp)
        }
        Err(e) => {
            tracing::warn!(session = %id, error = %e.message, "device session did not start");
            state.metrics.rejected(&pool.name, "device_error");
            let _ = finish(state, &id, &device, Some(&e.message)).await;
            Err(e)
        }
    }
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
            err(
                StatusCode::BAD_GATEWAY,
                "agent_unreachable",
                format!("the device's agent did not answer: {e}"),
            )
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
        return Err(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "prepare_failed",
            format!("the device could not be prepared: {msg}"),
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
        .post(format!("{}/session", d.appium_url.trim_end_matches('/')))
        .json(&new_session_body(caps))
        .send()
        .await
        .map_err(|e| {
            err(
                StatusCode::BAD_GATEWAY,
                "appium_unreachable",
                format!("Appium did not answer: {e}"),
            )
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
    let device = state.store.device(s.pod.as_deref()?).await.ok().flatten()?;
    let full = state
        .store
        .session_field(&s.id, "upstream")
        .await
        .ok()
        .flatten()?;
    Some((device, full))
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
    let _ = state.store.touch_device_session(&s.id).await;
    let ends = method == Method::DELETE && rest.is_none();
    let path = match rest {
        Some(r) => format!("/session/{upstream}/{r}"),
        None => format!("/session/{upstream}"),
    };
    let req = state
        .http
        .request(
            method,
            format!("{}{path}", device.appium_url.trim_end_matches('/')),
        )
        .header("content-type", "application/json")
        .body(body);
    let resp = match req.send().await {
        Ok(r) => crate::webdriver::relay(r).await,
        Err(e) => w3c_error(
            StatusCode::BAD_GATEWAY,
            "unknown error",
            &format!("Appium did not answer: {e}"),
        ),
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
    let Some((device, upstream)) = upstream_of(state, s).await else {
        return Ok(());
    };
    let _ = state
        .http
        .delete(format!(
            "{}/session/{upstream}",
            device.appium_url.trim_end_matches('/')
        ))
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
    let mut fields = vec![
        ("state", st.as_str().to_string()),
        ("endedMs", now_ms().to_string()),
    ];
    if let Some(e) = error {
        fields.push(("error", e.to_string()));
    }
    state.store.update_session(id, &fields).await?;
    if let Some(s) = state.store.session(id).await? {
        state.store.release_team_slot(&s.team).await?;
    }
    tracing::info!(session = %id, device = %d.id, state = st.as_str(), "device session finished");
    Ok(())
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
        .map_err(|e| err(StatusCode::BAD_GATEWAY, "agent_unreachable", e.to_string()))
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
    const ABANDONED_MS: u64 = 30 * 60 * 1000;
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
                .update_session(
                    &id,
                    &[
                        ("state", "failed".into()),
                        ("endedMs", now_ms().to_string()),
                        ("error", "the request was abandoned while waiting".into()),
                    ],
                )
                .await?;
            state.store.release_team_slot(&s.team).await?;
            tracing::warn!(session = %id, "failed an abandoned queued session");
        }
    }
    Ok(())
}

async fn reap_once(state: &AppState) -> Result<(), ApiError> {
    reap_abandoned(state).await?;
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
        assert_eq!(caps["appium:options"], json!({"noReset": true}));
    }
}
