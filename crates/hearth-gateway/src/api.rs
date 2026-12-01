//! The JSON API used by the CLI and the UI. Every route is scoped to the caller's team.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::TryStreamExt;
use hearth_core::store::{PoolCounts, SessionRecord};
use object_store::ObjectStoreExt;
use object_store::path::Path as ObjectPath;
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::auth::Team;
use crate::error::ApiError;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolView {
    name: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    platform: Option<String>,
    protocol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    playwright_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    os_version: Option<String>,
    max_sessions: u32,
    #[serde(flatten)]
    counts: PoolCounts,
    /// How long the longest-waiting client has waited; a pool short of devices or browsers.
    #[serde(skip_serializing_if = "Option::is_none")]
    oldest_wait_secs: Option<u64>,
}

/// `GET /api/pools`: browser pools, then device pools.
pub async fn pools(
    State(state): State<AppState>,
    _team: Team,
) -> Result<Json<Vec<PoolView>>, ApiError> {
    let mut out = Vec::new();
    for p in state.store.pools().await? {
        out.push(PoolView {
            counts: state.store.pool_counts(&p.name).await?,
            oldest_wait_secs: crate::hosts::oldest_wait_secs(&state, &p.name).await?,
            kind: "browser",
            engine: Some(p.engine.to_string()),
            platform: None,
            protocol: p.protocol.to_string(),
            playwright_version: p.playwright_version.map(|v| v.to_string()),
            device_name: None,
            os_version: None,
            max_sessions: p.max_sessions,
            name: p.name,
        });
    }
    for p in state.store.device_pools().await? {
        out.push(PoolView {
            counts: state.store.pool_counts(&p.name).await?,
            oldest_wait_secs: crate::hosts::oldest_wait_secs(&state, &p.name).await?,
            kind: "device",
            engine: None,
            platform: Some(p.platform),
            protocol: "appium".into(),
            playwright_version: None,
            device_name: Some(p.device_name),
            os_version: Some(p.os_version),
            max_sessions: p.max_sessions,
            name: p.name,
        });
    }
    Ok(Json(out))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    team: String,
    active_sessions: u64,
    max_sessions: u32,
    /// Admins manage hosts.
    admin: bool,
}

pub async fn me(State(state): State<AppState>, team: Team) -> Result<Json<Me>, ApiError> {
    Ok(Json(Me {
        active_sessions: state.store.team_active(&team.0).await?,
        max_sessions: state.store.team_limit(&team.0).await?,
        admin: state.store.is_admin(&team.0).await?,
        team: team.0,
    }))
}

#[derive(Deserialize)]
pub struct ListQuery {
    limit: Option<isize>,
    state: Option<String>,
    /// Only sessions with exactly this name.
    name: Option<String>,
}

pub async fn sessions(
    State(state): State<AppState>,
    team: Team,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<SessionRecord>>, ApiError> {
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let wanted = |s: &SessionRecord| {
        q.state.as_deref().is_none_or(|w| s.state == w)
            && q.name
                .as_deref()
                .is_none_or(|w| s.name.as_deref() == Some(w))
    };
    if q.state.is_none() && q.name.is_none() {
        return Ok(Json(state.store.team_sessions(&team.0, limit).await?));
    }
    // Filter first, then limit: `?state=failed&limit=3` is the three newest failed sessions, not
    // the failed ones among the three newest. Reads pages of the team's recent sessions until it
    // has enough, up to a bound so a busy team's request stays cheap.
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < FILTER_SCAN_MAX && (out.len() as isize) < limit {
        let page = state
            .store
            .team_sessions_page(&team.0, offset, FILTER_PAGE)
            .await?;
        let done = (page.len() as isize) < FILTER_PAGE;
        out.extend(page.into_iter().filter(|s| wanted(s)));
        offset += FILTER_PAGE;
        if done {
            break;
        }
    }
    out.truncate(limit as usize);
    Ok(Json(out))
}

/// Sessions read per page, and at most, when a list is filtered by state or name.
const FILTER_PAGE: isize = 500;
const FILTER_SCAN_MAX: isize = 5000;

async fn own_session(state: &AppState, team: &Team, id: &str) -> Result<SessionRecord, ApiError> {
    match state.store.session(id).await? {
        // Another team's session looks exactly like a missing one.
        Some(s) if s.team == team.0 => Ok(s),
        _ => Err(ApiError::not_found("session")),
    }
}

pub async fn session(
    State(state): State<AppState>,
    team: Team,
    Path(id): Path<String>,
) -> Result<Json<SessionRecord>, ApiError> {
    Ok(Json(own_session(&state, &team, &id).await?))
}

/// Streams one artifact from object storage.
pub async fn artifact(
    State(state): State<AppState>,
    team: Team,
    Path((id, name)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let s = own_session(&state, &team, &id).await?;
    let (Some(objects), Some(prefix)) = (&state.objects, &s.artifact_prefix) else {
        return Err(ApiError::not_found("artifact"));
    };
    if !s.artifacts.iter().any(|a| a == &name) {
        return Err(ApiError::not_found("artifact"));
    }
    let got = objects
        .get(&ObjectPath::from(format!("{prefix}/{name}")))
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    let size = got.meta.size;
    let stream = got.into_stream().map_err(std::io::Error::other);
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type(&name).to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
            (header::CACHE_CONTROL, "private, max-age=3600".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CONTENT_DISPOSITION, disposition(&name)),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

/// Videos and images play inline; everything else downloads.
fn disposition(name: &str) -> String {
    let inline = matches!(
        name.rsplit('.').next().unwrap_or_default(),
        "mp4" | "webm" | "png" | "jpg"
    );
    format!(
        "{}; filename=\"{name}\"",
        if inline { "inline" } else { "attachment" }
    )
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default() {
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "zip" => "application/zip",
        "har" | "json" => "application/json",
        "png" => "image/png",
        "log" | "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::content_type;

    #[test]
    fn content_types_by_extension() {
        assert_eq!(content_type("video.mp4"), "video/mp4");
        assert_eq!(
            content_type("playwright-server.log"),
            "text/plain; charset=utf-8"
        );
        assert_eq!(content_type("weird"), "application/octet-stream");
    }
}
