//! Playwright's own remote protocol and CDP:
//! `chromium.connect("wss://<farm>/playwright/chromium")` and
//! `chromium.connectOverCDP("wss://<farm>/cdp/chromium")`.
//!
//! The gateway picks a pool from the engine and the client's Playwright version, waits for a pod,
//! then splices the client's WebSocket straight through to that pod.

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use hearth_core::model::{
    Engine, MinorVersion, Protocol, UnknownVideo, VIDEO_OFF, choose_pool, clean_session_name,
    wants_video,
};
use hearth_core::proxy::{
    Refused, header_value, is_websocket_upgrade, pick_headers, splice_websocket,
};

use crate::AppState;
use crate::allocate::{Allocated, Client, Want, allocate};
use crate::auth::Team;
use crate::error::ApiError;

pub const NODE_TOKEN_HEADER: &str = "x-hearth-node-token";
/// Names a Playwright or CDP session, e.g. after the test case.
pub const NAME_HEADER: &str = "x-hearth-name";
/// `off` keeps a session off the record: nothing is recorded or stored.
pub const VIDEO_HEADER: &str = "x-hearth-video";

pub async fn connect(
    state: State<AppState>,
    team: Team,
    path: Path<String>,
    query: Query<HashMap<String, String>>,
    req: Request,
) -> Result<Response, ApiError> {
    open(state, team, path, query, req, false).await
}

pub async fn connect_cdp(
    state: State<AppState>,
    team: Team,
    path: Path<String>,
    query: Query<HashMap<String, String>>,
    req: Request,
) -> Result<Response, ApiError> {
    open(state, team, path, query, req, true).await
}

fn parse_engine(engine: &str) -> Result<Engine, ApiError> {
    engine
        .parse()
        .map_err(|e: hearth_core::model::UnknownEngine| {
            ApiError::new(StatusCode::NOT_FOUND, "unknown_engine", e.to_string())
        })
}

fn check_browser_header(headers: &HeaderMap, engine: Engine) -> Result<(), ApiError> {
    match headers
        .get("x-playwright-browser")
        .and_then(|v| v.to_str().ok())
    {
        Some(asked) if asked != engine.as_str() => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "engine_mismatch",
            format!("this URL serves {engine}, but the client asked for {asked}"),
        )),
        _ => Ok(()),
    }
}

async fn open(
    State(state): State<AppState>,
    team: Team,
    Path(engine): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    mut req: Request,
    cdp: bool,
) -> Result<Response, ApiError> {
    if !is_websocket_upgrade(req.headers()) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "not_websocket",
            "connect with Playwright: chromium.connect(\"wss://<farm>/playwright/chromium?token=<key>\")",
        ));
    }
    let engine = parse_engine(&engine)?;
    if cdp && engine != Engine::Chromium {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_cdp",
            "CDP is only available for chromium",
        ));
    }
    if !cdp {
        check_browser_header(req.headers(), engine)?;
    }
    let video = session_video(req.headers(), &query)?;
    let user_agent = req
        .headers()
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let version = query
        .get("version")
        .and_then(|v| MinorVersion::parse(v))
        .or_else(|| {
            if cdp {
                None
            } else {
                user_agent
                    .as_deref()
                    .and_then(MinorVersion::from_playwright_user_agent)
            }
        });

    let pools = state.store.pools().await?;
    let pool = choose_pool(
        &pools,
        engine,
        Protocol::Playwright,
        version,
        query.get("pool").map(String::as_str),
    )
    .map_err(|e| ApiError::new(StatusCode::PRECONDITION_REQUIRED, "no_pool", e.to_string()))?
    .clone();
    let protocol = if cdp { "cdp" } else { "playwright" };
    let want = Want {
        pool: &pool.name,
        kind: engine.as_str(),
        queue_timeout_secs: pool.queue_timeout_secs,
    };
    let got = allocate(
        &state.store,
        &state.metrics,
        &want,
        &team.0,
        protocol,
        Client {
            user_agent,
            name: session_name(req.headers(), &query),
            video,
        },
    )
    .await?;
    log_allocated(&got, &team, &pool.name);

    let headers = req.headers().clone();
    let upgrade = hyper::upgrade::on(&mut req);
    let mut path = format!("/session/{}?protocol={protocol}", got.session.id);
    if !video {
        path.push_str("&video=");
        path.push_str(VIDEO_OFF);
    }
    let mut forward = if cdp {
        HeaderMap::new()
    } else {
        pick_headers(&headers, &["user-agent", "x-playwright-*"])
    };
    forward.insert(NODE_TOKEN_HEADER, header_value(&got.pod.token)?);
    match splice_websocket(upgrade, &headers, &got.pod.addr, &path, forward).await {
        Ok(spliced) => {
            state.metrics.started(&pool.name);
            Ok(spliced.response.map(Body::new))
        }
        Err(e) => {
            // The pod records the failure and gives its slot back.
            tracing::warn!(session = %got.session.id, error = %format!("{e:#}"), "pod refused the session");
            state.metrics.rejected(&pool.name, "pod_error");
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

/// The session name from the `x-hearth-name` header or the `name` query parameter.
fn session_name(headers: &HeaderMap, query: &HashMap<String, String>) -> Option<String> {
    headers
        .get(NAME_HEADER)
        .and_then(|v| v.to_str().ok())
        .or(query.get("name").map(String::as_str))
        .and_then(clean_session_name)
}

/// Whether to record the session, from the `x-hearth-video` header and the `video` query
/// parameter. One `off` is enough: a session meant to be private is never recorded because
/// another place says `on`.
pub fn session_video(
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> Result<bool, UnknownVideo> {
    let header = headers
        .get(VIDEO_HEADER)
        .map(|v| String::from_utf8_lossy(v.as_bytes()));
    let header = wants_video(header.as_deref())?;
    let query = wants_video(query.get("video").map(String::as_str))?;
    Ok(header && query)
}

pub fn log_allocated(got: &Allocated, team: &Team, pool: &str) {
    tracing::info!(
        session = %got.session.id,
        team = %team.0,
        pool,
        pod = %got.pod.name,
        waited_ms = got.waited.as_millis() as u64,
        "session allocated"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn the_recording_is_turned_off_by_header_or_query() {
        let none = HeaderMap::new();
        let query = |v: &str| HashMap::from([("video".to_string(), v.to_string())]);
        let header = |v: &'static str| {
            HeaderMap::from_iter([(VIDEO_HEADER.parse().unwrap(), HeaderValue::from_static(v))])
        };
        assert_eq!(session_video(&none, &HashMap::new()), Ok(true));
        assert_eq!(session_video(&none, &query("off")), Ok(false));
        assert_eq!(session_video(&header("off"), &HashMap::new()), Ok(false));
        assert_eq!(session_video(&header("off"), &query("on")), Ok(false));
        assert_eq!(session_video(&header("on"), &query("off")), Ok(false));
        assert!(session_video(&header("off"), &query("of")).is_err());
        let err = ApiError::from(session_video(&header("none"), &HashMap::new()).unwrap_err());
        assert_eq!(
            (err.status, err.code),
            (StatusCode::BAD_REQUEST, "bad_video")
        );
    }
}
