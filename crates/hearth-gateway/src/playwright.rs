//! Playwright's own remote protocol: `browserType.connect("wss://<farm>/playwright/<engine>")`.
//!
//! The gateway picks a pool from the engine and the client's Playwright version, waits for a pod,
//! then splices the client's WebSocket straight through to that pod.

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use hearth_core::model::{Engine, MinorVersion, choose_pool};
use hearth_core::proxy::{Refused, is_websocket_upgrade, pick_headers, splice_websocket};

use crate::AppState;
use crate::allocate::allocate;
use crate::auth::Team;
use crate::error::ApiError;

pub async fn connect(
    State(state): State<AppState>,
    team: Team,
    Path(engine): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    mut req: Request,
) -> Result<Response, ApiError> {
    if !is_websocket_upgrade(req.headers()) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "not_websocket",
            "connect with Playwright: chromium.connect(\"wss://<farm>/playwright/chromium?token=<key>\")",
        ));
    }
    let engine: Engine = engine
        .parse()
        .map_err(|e: hearth_core::model::UnknownEngine| {
            ApiError::new(StatusCode::NOT_FOUND, "unknown_engine", e.to_string())
        })?;
    if let Some(asked) = req
        .headers()
        .get("x-playwright-browser")
        .and_then(|v| v.to_str().ok())
        && asked != engine.as_str()
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "engine_mismatch",
            format!("this URL serves {engine}, but the client asked for {asked}"),
        ));
    }
    let user_agent = req
        .headers()
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let version = query
        .get("version")
        .and_then(|v| MinorVersion::parse(v))
        .or_else(|| {
            user_agent
                .as_deref()
                .and_then(MinorVersion::from_playwright_user_agent)
        });

    let pools = state.store.pools().await?;
    let pool = choose_pool(&pools, engine, version)
        .map_err(|e| ApiError::new(StatusCode::PRECONDITION_REQUIRED, "no_pool", e.to_string()))?
        .clone();

    let got = allocate(
        &state.store,
        &state.metrics,
        &pool,
        &team.0,
        "playwright",
        user_agent,
    )
    .await?;
    tracing::info!(
        session = %got.session.id,
        team = %team.0,
        pool = %pool.name,
        pod = %got.pod.name,
        waited_ms = got.waited.as_millis() as u64,
        "session allocated"
    );

    let headers = req.headers().clone();
    let upgrade = hyper::upgrade::on(&mut req);
    let path = format!("/session/{}?token={}", got.session.id, got.pod.token);
    let forward = pick_headers(&headers, &["user-agent", "x-playwright-*"]);
    match splice_websocket(upgrade, &headers, &got.pod.addr, &path, forward).await {
        Ok(spliced) => {
            state.metrics.started(&pool);
            Ok(spliced.response.map(Body::new))
        }
        Err(e) => {
            // The pod records the failure and gives its slot back when its claim times out.
            tracing::warn!(session = %got.session.id, error = %format!("{e:#}"), "pod refused the session");
            state.metrics.rejected(&pool, "pod_error");
            match e.downcast::<Refused>() {
                Ok(r) => Ok((r.status, r.body).into_response()),
                Err(_) => Err(ApiError::new(
                    StatusCode::BAD_GATEWAY,
                    "pod_unreachable",
                    "the browser pod could not be reached; try again",
                )),
            }
        }
    }
}
