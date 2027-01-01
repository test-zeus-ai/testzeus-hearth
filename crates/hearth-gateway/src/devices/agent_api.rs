//! The gateway side of the agent protocol: heartbeats, app downloads and artifact uploads.
//! Agents never see Redis or object storage.

use axum::Json;
use axum::body::Body;
use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::TryStreamExt;
use hearth_core::auth::hash_key;
use hearth_core::devices::Heartbeat;
use hearth_core::model::SessionState;
use hearth_core::store::SessionRecord;
use object_store::ObjectStoreExt;
use serde::Deserialize;
use serde_json::json;

use crate::AppState;
use crate::apps::app_path;
use crate::error::ApiError;

/// An agent, identified by its token; `0` is the host it may speak for.
pub struct Agent(pub String);

impl FromRequestParts<AppState> for Agent {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .ok_or_else(|| {
                ApiError::new(
                    StatusCode::UNAUTHORIZED,
                    "missing_token",
                    "agents send `Authorization: Bearer <agent token>`",
                )
            })?;
        let hash = hash_key(token);
        let host = match state.store.host_for_agent_token_hash(&hash).await? {
            Some(h) => Some(h),
            None => state.store.host_for_host_token_hash(&hash).await?,
        };
        match host {
            Some(host) => Ok(Agent(host)),
            None => Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "bad_token",
                "this agent token is not known to the farm",
            )),
        }
    }
}

/// `POST /internal/agent/heartbeat`.
pub async fn heartbeat(
    State(state): State<AppState>,
    Agent(host): Agent,
    Json(mut hb): Json<Heartbeat>,
) -> Result<Response, ApiError> {
    let rec = state.store.host(&hb.host).await?;
    if rec.is_some() {
        // A host managed from the farm may still report a device whose pool was just removed
        // from its plan; leave that device out instead of refusing the heartbeat, so the agent
        // gets the new plan and removes it.
        let known = state.store.configured_device_pools().await?;
        hb.devices.retain(|d| {
            known
                .iter()
                .any(|p| p.name == d.pool && p.platform.eq_ignore_ascii_case(&d.platform))
        });
    }
    check_heartbeat(&state, &host, &hb).await?;
    let draining = rec
        .as_ref()
        .is_some_and(|r| r.mode == hearth_core::hosts::HostMode::Draining);
    let live = state.store.host_live(&hb.host).await?;
    crate::hosts::maybe_check_reach(&state, &hb.host, &hb.agent_url, live.as_ref());
    for lost in state.store.record_heartbeat(&hb, draining).await? {
        if state.store.take_device_session(&lost).await? {
            tracing::warn!(session = %lost, host = %host, "the device's agent lost the session");
            state
                .store
                .end_session(
                    &lost,
                    SessionState::Failed,
                    Some("the device restarted during the session"),
                )
                .await?;
        }
    }
    let release = crate::devices::release_orders(&state, &hb).await?;
    // Hosts added from the farm get their plan back; configured hosts keep their own file.
    let mut body = match rec {
        Some(r) => {
            let pools = state.store.managed_pools().await?;
            json!({
                "ok": true,
                "managed": true,
                "draining": draining,
                "plan": hearth_core::hosts::plan_groups(&r.plan, &pools),
            })
        }
        None => json!({"ok": true}),
    };
    if !release.is_empty() {
        body["release"] = json!(release);
    }
    // Agents follow the farm's telemetry setting.
    body["telemetry"] = json!(hearth_core::telemetry::settings());
    if let Some(id) = hearth_core::telemetry::farm_id() {
        body["farmId"] = json!(id);
    }
    Ok(Json(body).into_response())
}

/// What an agent may report: its own host (or, for the shared in-cluster token, hosts under it),
/// device ids under that host, only pools defined as `DevicePool`s, and an agent URL the gateway
/// may call.
async fn check_heartbeat(
    state: &AppState,
    token_host: &str,
    hb: &Heartbeat,
) -> Result<(), ApiError> {
    let forbidden =
        |code: &'static str, msg: String| ApiError::new(StatusCode::FORBIDDEN, code, msg);
    // Only the shared in-cluster token speaks for several hosts (one per emulator pod).
    let sub_host = token_host == IN_CLUSTER_HOST && hb.host.starts_with(&format!("{token_host}-"));
    if hb.host != token_host && !sub_host {
        return Err(forbidden(
            "wrong_host",
            format!("this token speaks for host {token_host:?}"),
        ));
    }
    let prefix = format!("{}-", hb.host);
    if let Some(bad) = hb.devices.iter().find(|d| !d.id.starts_with(&prefix)) {
        return Err(forbidden(
            "wrong_device",
            format!(
                "device ids from {} must start with {prefix:?}; got {:?}",
                hb.host, bad.id
            ),
        ));
    }
    let configured = state.store.configured_device_pools().await?;
    let browser = state.store.pools().await?;
    for d in &hb.devices {
        let known = configured
            .iter()
            .any(|p| p.name == d.pool && p.platform.eq_ignore_ascii_case(&d.platform));
        if !known || browser.iter().any(|p| p.name == d.pool) {
            return Err(forbidden(
                "unknown_pool",
                format!(
                    "device pool {:?} ({}) is not a DevicePool on this farm; create it first",
                    d.pool, d.platform
                ),
            ));
        }
    }
    if !callable_url(&hb.agent_url) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_agent_url",
            "agentUrl must be an http(s) URL the gateway can reach (not loopback or link-local)",
        ));
    }
    Ok(())
}

/// The agent token label value of in-cluster emulator pods.
pub const IN_CLUSTER_HOST: &str = "cluster";

/// An agent URL the gateway may call: http(s), with a host that is not loopback, link-local or a
/// cloud metadata name.
pub fn callable_url(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") || url.username() != "" || url.password().is_some()
    {
        return false;
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) => {
            !(ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast())
        }
        Some(url::Host::Ipv6(ip)) => {
            !(ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xffc0) == 0xfe80)
        }
        Some(url::Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            !(d == "localhost"
                || d.ends_with(".localhost")
                || d == "metadata.google.internal"
                || d == "metadata")
        }
        None => false,
    }
}

/// `GET /internal/agent/apps/{sha256}`.
pub async fn download_app(
    State(state): State<AppState>,
    _agent: Agent,
    Path(sha): Path<String>,
) -> Result<Response, ApiError> {
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError::not_found("app"));
    }
    let objects = state
        .objects
        .as_ref()
        .ok_or_else(|| ApiError::not_found("app"))?;
    let got = objects
        .get(&app_path(&sha))
        .await
        .map_err(|_| ApiError::not_found("app"))?;
    let size = got.meta.size;
    let stream = got.into_stream().map_err(std::io::Error::other);
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

use crate::apps::safe_artifact_name as safe_name;

/// `PUT /internal/agent/sessions/{session}/artifacts/{name}`.
pub async fn upload_artifact(
    State(state): State<AppState>,
    Agent(host): Agent,
    Path((session, name)): Path<(String, String)>,
    req: Request,
) -> Result<Response, ApiError> {
    if !safe_name(&name) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_name",
            "artifact names are letters, digits, '.', '-' and '_'",
        ));
    }
    let s = hosted_session(&state, &host, &session).await?;
    crate::apps::store_artifact(&state, &s, &name, req.into_body()).await?;
    Ok(StatusCode::CREATED.into_response())
}

/// A session on one of the host's devices, running or ended.
async fn hosted_session(
    state: &AppState,
    host: &str,
    session: &str,
) -> Result<SessionRecord, ApiError> {
    let s = state
        .store
        .session(session)
        .await?
        .ok_or_else(|| ApiError::not_found("session"))?;
    let device = state
        .store
        .device(s.pod.as_deref().unwrap_or_default())
        .await?;
    if device.is_none_or(|d| d.host != host) {
        return Err(ApiError::not_found("session"));
    }
    Ok(s)
}

#[derive(Deserialize)]
pub struct Lost {
    error: String,
}

/// `POST /internal/agent/sessions/{session}/artifact-error`: some of the session's files were
/// lost. The session has ended by now, so this cannot be part of how it ended.
pub async fn artifact_error(
    State(state): State<AppState>,
    Agent(host): Agent,
    Path(session): Path<String>,
    Json(body): Json<Lost>,
) -> Result<Response, ApiError> {
    let s = hosted_session(&state, &host, &session).await?;
    state.store.set_artifact_error(&s.id, &body.error).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::{callable_url, safe_name};

    #[test]
    fn agent_urls_must_be_reachable_and_not_metadata() {
        assert!(callable_url("http://10.0.0.5:4800"));
        assert!(callable_url("http://host.docker.internal:4800"));
        assert!(!callable_url("http://127.0.0.1:4800"));
        assert!(!callable_url("http://169.254.169.254/"));
        assert!(!callable_url("http://metadata.google.internal/"));
        assert!(!callable_url("file:///etc/passwd"));
        assert!(!callable_url("http://user:pw@10.0.0.5/"));
        assert!(!callable_url("http://[::1]:80/"));
    }

    #[test]
    fn artifact_names_cannot_escape() {
        assert!(safe_name("video.mp4"));
        assert!(safe_name("device-log_1.txt"));
        assert!(!safe_name("../x"));
        assert!(!safe_name(".hidden"));
        assert!(!safe_name("a/b"));
        assert!(!safe_name(""));
    }
}
