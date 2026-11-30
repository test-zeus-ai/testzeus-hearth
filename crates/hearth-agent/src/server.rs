//! The agent's HTTP API, called by the gateway with the agent's own token.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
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
        .route("/devices/{id}/appium/{*path}", any(appium))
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

#[derive(serde::Deserialize)]
struct StreamQuery {
    #[serde(default)]
    frame: Option<u8>,
}

async fn stream(
    State(agent): State<Arc<Agent>>,
    Path(id): Path<String>,
    Query(q): Query<StreamQuery>,
) -> Result<Response, ApiError> {
    let mut frames = agent.frames(&id).await?;
    if q.frame == Some(1) {
        // One JPEG, for thumbnails.
        let jpeg = match frames.next().await {
            Some(Ok(jpeg)) => jpeg,
            _ => {
                return Err(ApiError {
                    status: 502,
                    message: "no frame".into(),
                });
            }
        };
        return Response::builder()
            .header(header::CONTENT_TYPE, "image/jpeg")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(jpeg))
            .map_err(|e| ApiError {
                status: 500,
                message: e.to_string(),
            });
    }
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

/// Largest W3C command body passed to Appium.
const MAX_COMMAND_BODY: usize = 64 * 1024 * 1024;

/// `ANY /devices/{id}/appium/session...`: W3C commands for the device's running session,
/// forwarded to its Appium on localhost. Nothing outside `/session` is reachable.
async fn appium(
    State(agent): State<Arc<Agent>>,
    Path((id, path)): Path<(String, String)>,
    req: Request,
) -> Result<Response, ApiError> {
    let bad = |m: &str| ApiError {
        status: 400,
        message: m.to_string(),
    };
    if !(path == "session" || path.starts_with("session/")) {
        return Err(bad("only W3C session commands are forwarded"));
    }
    if path.split('/').any(|seg| seg == ".." || seg == ".") || path.contains(['?', '#', '\\', '%'])
    {
        return Err(bad("bad command path"));
    }
    let base = agent.appium_for_session(&id).await?;
    let method = req.method().clone();
    let body = axum::body::to_bytes(req.into_body(), MAX_COMMAND_BODY)
        .await
        .map_err(|_| ApiError {
            status: 413,
            message: "command body too large".into(),
        })?;
    let resp = reqwest::Client::new()
        .request(method, format!("{}/{path}", base.trim_end_matches('/')))
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(body)
        .send()
        .await
        .map_err(|e| ApiError {
            status: 502,
            message: format!("Appium did not answer: {e}"),
        })?;
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let bytes = resp.bytes().await.unwrap_or_default();
    Ok((
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        Body::from(bytes),
    )
        .into_response())
}
