//! Watching and driving a running session from the UI: live view, take control, stop.

use axum::body::Body;
use std::collections::HashMap;

use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use hearth_core::proxy::{header_value, is_websocket_upgrade, splice_websocket};
use hearth_core::store::{PodInfo, SessionRecord};

use crate::AppState;
use crate::auth::Team;
use crate::devices;
use crate::error::ApiError;
use crate::playwright::NODE_TOKEN_HEADER;

fn unreachable(e: reqwest::Error) -> ApiError {
    tracing::warn!(error = %e, "browser pod unreachable");
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "pod_unreachable",
        "the browser pod did not answer",
    )
}

async fn running(state: &AppState, team: &Team, id: &str) -> Result<SessionRecord, ApiError> {
    match state.store.session(id).await? {
        Some(s) if s.team == team.0 => match s.state.as_str() {
            "running" | "queued" => Ok(s),
            _ => Err(ApiError::new(
                StatusCode::CONFLICT,
                "not_running",
                "this session has ended",
            )),
        },
        _ => Err(ApiError::not_found("session")),
    }
}

async fn pod_of(state: &AppState, s: &SessionRecord) -> Result<PodInfo, ApiError> {
    let name = s.pod.as_deref().ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "not_running",
            "this session has no browser yet",
        )
    })?;
    state.store.pod(name).await?.ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "not_running",
            "this session has ended",
        )
    })
}

fn is_device(s: &SessionRecord) -> bool {
    s.protocol == "appium"
}

/// `GET /api/sessions/{id}/live`: MJPEG.
pub async fn live(
    State(state): State<AppState>,
    team: Team,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let s = running(&state, &team, &id).await?;
    let frame = q.get("frame").is_some_and(|v| v == "1");
    let upstream = if is_device(&s) {
        devices::stream(&state, &s, frame).await?
    } else {
        let pod = pod_of(&state, &s).await?;
        let suffix = if frame { "?frame=1" } else { "" };
        state
            .http
            .get(format!("http://{}/live{suffix}", pod.addr))
            .header(NODE_TOKEN_HEADER, &pod.token)
            .send()
            .await
            .map_err(unreachable)?
    };
    if !upstream.status().is_success() {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "no_stream",
            "the live view is not available",
        ));
    }
    let content_type = upstream
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("multipart/x-mixed-replace; boundary=frame")
        .to_string();
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        Body::from_stream(upstream.bytes_stream()),
    )
        .into_response())
}

/// `GET /api/sessions/{id}/control`: WebSocket of input events.
pub async fn control(
    State(state): State<AppState>,
    team: Team,
    Path(id): Path<String>,
    mut req: Request,
) -> Result<Response, ApiError> {
    if !is_websocket_upgrade(req.headers()) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "not_websocket",
            "open this as a WebSocket",
        ));
    }
    let s = running(&state, &team, &id).await?;
    if is_device(&s) {
        return devices::control(state, s, req).await;
    }
    let pod = pod_of(&state, &s).await?;
    let headers = req.headers().clone();
    let upgrade = hyper::upgrade::on(&mut req);
    let mut forward = HeaderMap::new();
    forward.insert(NODE_TOKEN_HEADER, header_value(&pod.token)?);
    let spliced = splice_websocket(upgrade, &headers, &pod.addr, "/control", forward)
        .await
        .map_err(|e| {
            tracing::warn!(error = %format!("{e:#}"), "browser pod unreachable");
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "pod_unreachable",
                "the browser pod did not answer",
            )
        })?;
    state.open.spawn(spliced.done);
    Ok(spliced.response.map(Body::new))
}

/// `DELETE /api/sessions/{id}`: ends a running session.
pub async fn stop(
    State(state): State<AppState>,
    team: Team,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let s = running(&state, &team, &id).await?;
    if is_device(&s) {
        devices::end(&state, &s, Some("stopped by a user")).await?;
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    let pod = pod_of(&state, &s).await?;
    let resp = state
        .http
        .post(format!("http://{}/stop", pod.addr))
        .header(NODE_TOKEN_HEADER, &pod.token)
        .send()
        .await
        .map_err(unreachable)?;
    match resp.status().as_u16() {
        202 => Ok(StatusCode::ACCEPTED.into_response()),
        409 => Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_running",
            "this session has ended",
        )),
        code => Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "pod_error",
            format!("the pod answered {code}"),
        )),
    }
}
