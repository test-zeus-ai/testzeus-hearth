//! The W3C WebDriver endpoint, `/wd/hub` (and the bare root, as Selenium Grid 4 serves it).
//! Browser sessions go to a WebDriver pod; mobile sessions go to a device (see `devices`).

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use hearth_core::model::{Protocol, UnknownVideo, Video, choose_pool};
use hearth_core::store::SessionRecord;
use hearth_core::w3c::{
    Target, error_body, merged_capabilities, session_name, target, video_from_caps,
};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::allocate::{Client, Want, allocate};
use crate::auth::{SessionCaller, Team, W3cTeam};
use crate::devices;
use crate::error::ApiError;
use crate::playwright::{NODE_TOKEN_HEADER, QueryPairs, log_allocated, video_from_request};

/// A W3C error response.
pub fn w3c_error(status: StatusCode, error: &str, message: &str) -> Response {
    (status, Json(error_body(error, message))).into_response()
}

/// Turns a farm error into the W3C shape, keeping its status and `Retry-After`.
pub fn w3c_from(e: ApiError, error: &str) -> Response {
    let retry = e.retry_after_secs;
    let mut resp = w3c_error(e.status, error, &e.message);
    if let Some(secs) = retry {
        resp.headers_mut().insert("retry-after", secs.into());
    }
    resp
}

/// `GET /wd/hub/status`.
pub async fn status(State(state): State<AppState>) -> Response {
    let ready = state.store.ping().await.is_ok();
    Json(json!({"value": {"ready": ready, "message": if ready { "Hearth is ready" } else { "Hearth cannot reach its state store" }}}))
        .into_response()
}

/// Whether to record the session. The capability is the documented way; the header and the query
/// parameter of the other protocols count too, and one `off` is enough.
fn wanted_video(
    headers: &HeaderMap,
    query: &[(String, String)],
    caps: &Map<String, Value>,
) -> Result<Video, UnknownVideo> {
    Ok(video_from_request(headers, query)?.and(video_from_caps(caps)?))
}

/// The farm always records a device: a session that asked for no recording must not start on one.
fn records_against_its_will(target: &Target, video: Video) -> bool {
    matches!(target, Target::Device { .. }) && video == Video::Off
}

/// `POST /wd/hub/session`.
pub async fn new_session(
    State(state): State<AppState>,
    W3cTeam(team): W3cTeam,
    Query(query): Query<QueryPairs>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Ok(request) = serde_json::from_slice::<Value>(&body) else {
        return w3c_error(
            StatusCode::BAD_REQUEST,
            "invalid argument",
            "the new-session body must be JSON",
        );
    };
    let caps = merged_capabilities(&request);
    let video = match wanted_video(&headers, &query, &caps) {
        Ok(v) => v,
        Err(e) => return w3c_error(StatusCode::BAD_REQUEST, "invalid argument", &e.to_string()),
    };
    let client = Client {
        user_agent: headers
            .get("user-agent")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        name: session_name(&caps),
        video,
    };
    match target(&caps) {
        Err(msg) => w3c_error(StatusCode::BAD_REQUEST, "session not created", &msg),
        Ok(Target::Browser { engine, pool }) => {
            let result =
                browser_session(&state, &team, engine, pool.as_deref(), client, body).await;
            result.unwrap_or_else(|e| w3c_from(e, "session not created"))
        }
        Ok(t) if records_against_its_will(&t, client.video) => w3c_error(
            StatusCode::BAD_REQUEST,
            "invalid argument",
            "a device session is always recorded; only browser sessions can turn the video off",
        ),
        Ok(device) => devices::new_session(&state, &team, device, &caps, client).await,
    }
}

async fn browser_session(
    state: &AppState,
    team: &Team,
    engine: hearth_core::model::Engine,
    pool: Option<&str>,
    client: Client,
    body: Bytes,
) -> Result<Response, ApiError> {
    let pools = state.store.pools().await?;
    let pool = choose_pool(&pools, engine, Protocol::Webdriver, None, pool)
        .map_err(|e| ApiError::new(StatusCode::NOT_FOUND, "no_pool", e.to_string()))?
        .clone();
    let want = Want {
        pool: &pool.name,
        kind: engine.as_str(),
        queue_timeout_secs: pool.queue_timeout_secs,
    };
    let video = client.video;
    let got = allocate(
        &state.store,
        &state.metrics,
        &want,
        &team.0,
        "webdriver",
        client,
    )
    .await?;
    log_allocated(&got, team, &pool.name);
    let url = node_url(&got.pod.addr, &got.session.id, video);
    let resp = state
        .http
        .post(url)
        .header(NODE_TOKEN_HEADER, &got.pod.token)
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|e| {
            ApiError::new(StatusCode::BAD_GATEWAY, "pod_unreachable", {
                tracing::warn!(error = %e, "browser pod unreachable");
                "the browser pod did not answer; try again".to_string()
            })
        })?;
    if resp.status().is_success() {
        state.metrics.started(&pool.name);
    } else {
        state.metrics.rejected(&pool.name, "pod_error");
    }
    Ok(relay(resp).await)
}

/// The pod's URL for a new session. The pod records unless it is told `video=off`.
fn node_url(addr: &str, session: &str, video: Video) -> String {
    let url = format!("http://{addr}/wd/new/{session}");
    match video {
        Video::On => url,
        Video::Off => format!("{url}?video={}", video.as_str()),
    }
}

/// Copies a pod's or device's response back to the client.
pub async fn relay(resp: reqwest::Response) -> Response {
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let bytes = resp.bytes().await.unwrap_or_default();
    (
        status,
        [("content-type", "application/json; charset=utf-8")],
        Body::from(bytes),
    )
        .into_response()
}

/// Finds a session the caller owns; another team's session looks like a missing one.
pub async fn owned(
    state: &AppState,
    team: Option<&Team>,
    id: &str,
) -> Result<SessionRecord, Box<Response>> {
    match state.store.session(id).await {
        Ok(Some(s)) if team.is_none_or(|t| s.team == t.0) => Ok(s),
        Ok(_) => Err(Box::new(w3c_error(
            StatusCode::NOT_FOUND,
            "invalid session id",
            "no such session",
        ))),
        Err(e) => Err(Box::new(w3c_from(ApiError::from(e), "unknown error"))),
    }
}

/// `ANY /wd/hub/session/{id}[/...]`.
pub async fn command(
    State(state): State<AppState>,
    SessionCaller(team): SessionCaller,
    Path(params): Path<Vec<(String, String)>>,
    method: Method,
    body: Bytes,
) -> Response {
    let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let id = get("id").unwrap_or_default();
    let rest = get("rest");
    if !devices::safe_rest(rest.as_deref()) {
        return w3c_error(
            StatusCode::BAD_REQUEST,
            "invalid argument",
            "bad command path",
        );
    }
    let session = match owned(&state, team.as_ref(), &id).await {
        Ok(s) => s,
        Err(resp) => return *resp,
    };
    if session.protocol == "appium" {
        return devices::command(&state, &session, method, rest.as_deref(), body).await;
    }
    if session.protocol != "webdriver" {
        return w3c_error(
            StatusCode::NOT_FOUND,
            "invalid session id",
            "this is not a WebDriver session",
        );
    }
    let pod = match session.pod.as_deref() {
        Some(p) => state.store.pod(p).await.ok().flatten(),
        None => None,
    };
    let Some(pod) = pod else {
        return w3c_error(
            StatusCode::NOT_FOUND,
            "invalid session id",
            "this session has ended",
        );
    };
    let path = match rest {
        Some(r) => format!("/wd/session/{id}/{r}"),
        None => format!("/wd/session/{id}"),
    };
    let req = state
        .http
        .request(method, format!("http://{}{path}", pod.addr))
        .header(NODE_TOKEN_HEADER, &pod.token)
        .header("content-type", "application/json")
        .body(body);
    match req.send().await {
        Ok(r) => relay(r).await,
        Err(_) => w3c_error(
            StatusCode::NOT_FOUND,
            "invalid session id",
            "this session has ended",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playwright::VIDEO_HEADER;

    #[test]
    fn one_off_anywhere_turns_the_recording_off() {
        let caps = |v: &str| {
            merged_capabilities(
                &json!({"capabilities": {"alwaysMatch": {"hearth:options": {"video": v}}}}),
            )
        };
        let query = |v: &str| vec![("video".to_string(), v.to_string())];
        let mut on = HeaderMap::new();
        on.insert(VIDEO_HEADER, "on".parse().unwrap());
        assert_eq!(
            wanted_video(&HeaderMap::new(), &[], &Map::new()),
            Ok(Video::On)
        );
        assert_eq!(wanted_video(&on, &query("on"), &caps("on")), Ok(Video::On));
        assert_eq!(wanted_video(&on, &[], &caps("off")), Ok(Video::Off));
        assert_eq!(
            wanted_video(&on, &query("off"), &caps("on")),
            Ok(Video::Off)
        );
        assert!(wanted_video(&on, &query("of"), &caps("off")).is_err());
    }

    #[test]
    fn the_pod_is_told_not_to_record() {
        assert_eq!(
            node_url("10.0.0.1:3000", "s1", Video::Off),
            "http://10.0.0.1:3000/wd/new/s1?video=off"
        );
        assert_eq!(
            node_url("10.0.0.1:3000", "s1", Video::On),
            "http://10.0.0.1:3000/wd/new/s1"
        );
    }

    #[test]
    fn only_a_browser_can_go_unrecorded() {
        let to = |caps: Value| target(caps.as_object().unwrap()).unwrap();
        let device = to(json!({"platformName": "android"}));
        let browser = to(json!({"browserName": "chrome"}));
        assert!(records_against_its_will(&device, Video::Off));
        assert!(!records_against_its_will(&device, Video::On));
        assert!(!records_against_its_will(&browser, Video::Off));
    }
}
