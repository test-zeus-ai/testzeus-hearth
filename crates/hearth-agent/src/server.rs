//! The agent's HTTP API, called by the gateway with the agent's own token.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures::StreamExt;
use hearth_core::auth::constant_time_eq;
use serde_json::json;

use crate::agent::{Agent, ApiError};
use crate::mjpeg;
use crate::model::{PrepareRequest, PrepareResponse, ReleaseRequest};

pub fn router(agent: Arc<Agent>) -> Router {
    let protected = Router::new()
        .route("/devices/{id}/prepare", post(prepare))
        .route("/devices/{id}/release", post(release))
        .route("/devices/{id}/stream", get(stream))
        .route_layer(middleware::from_fn_with_state(agent.clone(), require_token));
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .merge(protected)
        .with_state(agent)
}

async fn require_token(State(agent): State<Arc<Agent>>, req: Request, next: Next) -> Response {
    let presented = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if constant_time_eq(presented.trim(), &agent.token) {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, "bad agent token").into_response()
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, Json(json!({ "error": self.message }))).into_response()
    }
}

async fn prepare(
    State(agent): State<Arc<Agent>>,
    Path(id): Path<String>,
    Json(req): Json<PrepareRequest>,
) -> Result<Json<PrepareResponse>, ApiError> {
    let caps = agent.prepare(&id, req).await?;
    Ok(Json(PrepareResponse { caps }))
}

async fn release(
    State(agent): State<Arc<Agent>>,
    Path(id): Path<String>,
    Json(req): Json<ReleaseRequest>,
) -> Result<StatusCode, ApiError> {
    agent.release(&id, &req.session).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn stream(
    State(agent): State<Arc<Agent>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let frames = agent.frames(&id).await?;
    let body = frames
        .take_while(|f| futures::future::ready(f.is_ok()))
        .map(|f| f.map(|jpeg| mjpeg::encode_part(&jpeg)));
    Response::builder()
        .header(header::CONTENT_TYPE, mjpeg::content_type())
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(body))
        .map_err(|e| ApiError {
            status: 500,
            message: e.to_string(),
        })
}
