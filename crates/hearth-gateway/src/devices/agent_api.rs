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
use object_store::ObjectStoreExt;
use object_store::buffered::BufWriter;
use object_store::path::Path as ObjectPath;
use serde_json::json;
use tokio::io::AsyncWriteExt;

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
        match state
            .store
            .host_for_agent_token_hash(&hash_key(token))
            .await?
        {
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
    Json(hb): Json<Heartbeat>,
) -> Result<Response, ApiError> {
    if hb.host != host {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "wrong_host",
            format!("this token speaks for host {host:?}"),
        ));
    }
    let prefix = format!("{host}-");
    if let Some(bad) = hb.devices.iter().find(|d| !d.id.starts_with(&prefix)) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "wrong_device",
            format!(
                "device ids from {host} must start with {prefix:?}; got {:?}",
                bad.id
            ),
        ));
    }
    for lost in state.store.record_heartbeat(&hb).await? {
        if state.store.take_device_session(&lost).await? {
            tracing::warn!(session = %lost, host = %host, "the device's agent lost the session");
            state
                .store
                .update_session(
                    &lost,
                    &[
                        ("state", SessionState::Failed.as_str().into()),
                        ("error", "the device restarted during the session".into()),
                    ],
                )
                .await?;
            if let Some(s) = state.store.session(&lost).await? {
                state.store.release_team_slot(&s.team).await?;
            }
        }
    }
    Ok(Json(json!({"ok": true})).into_response())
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

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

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
    let s = state
        .store
        .session(&session)
        .await?
        .ok_or_else(|| ApiError::not_found("session"))?;
    let device = state
        .store
        .device(s.pod.as_deref().unwrap_or_default())
        .await?;
    if device.is_none_or(|d| d.host != host) {
        return Err(ApiError::not_found("session"));
    }
    let objects = state.objects.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "no_storage",
            "the farm has no artifact storage",
        )
    })?;
    let prefix = crate::apps::session_prefix(&s);
    let mut writer = BufWriter::new(
        objects.clone(),
        ObjectPath::from(format!("{prefix}/{name}")),
    );
    let mut stream = req.into_body().into_data_stream();
    while let Some(chunk) = stream.try_next().await.map_err(|e| anyhow::anyhow!(e))? {
        writer
            .write_all(&chunk)
            .await
            .map_err(|e| anyhow::anyhow!(e))?;
    }
    writer.shutdown().await.map_err(|e| anyhow::anyhow!(e))?;
    state
        .store
        .add_session_artifact(&session, &prefix, &name)
        .await?;
    tracing::info!(session = %session, artifact = %name, "artifact stored");
    Ok(StatusCode::CREATED.into_response())
}

#[cfg(test)]
mod tests {
    use super::safe_name;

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
