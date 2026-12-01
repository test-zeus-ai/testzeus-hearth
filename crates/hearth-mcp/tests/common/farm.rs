//! A fake farm: the gateway routes the MCP server calls, with canned answers, recording every
//! request so tests can check what was sent.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use serde_json::{Value, json};

pub const KEY: &str = "test-key";
/// The first bytes of a JPEG, as `/live?frame=1` answers.
pub const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
/// A stand-in for a base64 PNG, as WebDriver screenshots answer.
pub const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUg==";
const ELEMENT: &str = "element-6066-11e4-a52e-4f735466cecf";

/// One request the farm saw.
#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub query: String,
    pub body: Value,
    pub headers: HeaderMap,
}

#[derive(Clone, Default)]
pub struct Farm {
    pub seen: Arc<Mutex<Vec<Seen>>>,
}

impl Farm {
    pub fn requests(&self) -> Vec<Seen> {
        self.seen.lock().expect("lock").clone()
    }

    /// The requests whose path ends with `suffix`.
    pub fn matching(&self, method: &str, suffix: &str) -> Vec<Seen> {
        self.requests()
            .into_iter()
            .filter(|s| s.method == method && s.path.ends_with(suffix))
            .collect()
    }

    fn record(
        &self,
        method: &Method,
        path: &str,
        query: Option<String>,
        headers: &HeaderMap,
        body: &[u8],
    ) {
        let body = serde_json::from_slice(body).unwrap_or(Value::Null);
        self.seen.lock().expect("lock").push(Seen {
            method: method.to_string(),
            path: path.to_owned(),
            query: query.unwrap_or_default(),
            body,
            headers: headers.clone(),
        });
    }
}

/// Starts the fake farm; answers its URL.
pub async fn start(farm: Farm) -> String {
    let app = Router::new()
        .route("/api/{*rest}", any(api))
        .route("/wd/hub/session", post(new_session))
        .route("/wd/hub/session/{id}", any(wd_command))
        .route("/wd/hub/session/{id}/{*rest}", any(wd_command))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(farm);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{addr}")
}

fn authorized(headers: &HeaderMap) -> bool {
    headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {KEY}"))
}

fn api_error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        axum::Json(json!({"error": {"code": code, "message": message}})),
    )
        .into_response()
}

fn w3c_error(status: StatusCode, error: &str, message: &str) -> Response {
    let body = json!({"value": {"error": error, "message": message, "stacktrace": ""}});
    (status, axum::Json(body)).into_response()
}

fn value(v: Value) -> Response {
    axum::Json(json!({ "value": v })).into_response()
}

async fn api(
    State(farm): State<Farm>,
    method: Method,
    Path(rest): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    farm.record(&method, &format!("/api/{rest}"), query, &headers, &body);
    if !authorized(&headers) {
        return api_error(StatusCode::UNAUTHORIZED, "bad_key", "unknown API key");
    }
    let parts: Vec<&str> = rest.split('/').collect();
    match (method.as_str(), parts.as_slice()) {
        ("GET", ["me"]) => {
            axum::Json(json!({"team": "qa", "activeSessions": 1, "maxSessions": 4})).into_response()
        }
        ("GET", ["pools"]) => axum::Json(pools()).into_response(),
        ("GET", ["sessions"]) => axum::Json(json!([session("s1"), session("s2")])).into_response(),
        ("GET", ["sessions", "missing"]) => {
            api_error(StatusCode::NOT_FOUND, "not_found", "no such session")
        }
        ("GET", ["sessions", id]) => axum::Json(session(id)).into_response(),
        ("DELETE", ["sessions", "ended"]) => {
            api_error(StatusCode::CONFLICT, "not_running", "the session has ended")
        }
        ("DELETE", ["sessions", _]) => StatusCode::ACCEPTED.into_response(),
        ("GET", ["sessions", _, "live"]) => {
            ([("content-type", "image/jpeg")], JPEG.to_vec()).into_response()
        }
        ("POST", ["apps"]) => upload(&headers, &body),
        ("GET", ["hosts"]) => axum::Json(json!([host("mac-1")])).into_response(),
        ("GET", ["hosts", "missing"]) => {
            api_error(StatusCode::NOT_FOUND, "not_found", "no such host")
        }
        ("GET", ["hosts", name]) => axum::Json(host(name)).into_response(),
        ("POST", ["hosts"]) => (
            StatusCode::CREATED,
            axum::Json(json!({"host": "mac-2", "joinCode": "hj_test", "expiresMs": 99})),
        )
            .into_response(),
        ("PUT", ["hosts", "mac-1", "plan"]) => {
            let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let count: u64 = req["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| d["count"].as_u64())
                .sum();
            if count > 6 {
                return api_error(
                    StatusCode::BAD_REQUEST,
                    "plan_does_not_fit",
                    "mac-1 has room for 6 devices; this plan asks for more",
                );
            }
            axum::Json(host("mac-1")).into_response()
        }
        ("POST", ["hosts", name, "drain" | "resume"]) => axum::Json(host(name)).into_response(),
        ("DELETE", ["hosts", name]) => {
            axum::Json(json!({"removed": name, "stoppedSessions": 0})).into_response()
        }
        _ => api_error(StatusCode::NOT_FOUND, "not_found", "no such route"),
    }
}

fn pools() -> Value {
    json!([
        {"name": "chromium", "kind": "browser", "engine": "chromium", "protocol": "playwright",
         "playwrightVersion": "1.64", "maxSessions": 50, "ready": 2, "leased": 1, "queued": 0},
        {"name": "selenium-chrome", "kind": "browser", "engine": "chromium", "protocol": "webdriver",
         "maxSessions": 20, "ready": 1, "leased": 0, "queued": 0},
        {"name": "pixel8", "kind": "device", "platform": "android", "protocol": "appium",
         "deviceName": "Pixel 8", "osVersion": "15", "maxSessions": 10, "ready": 0, "leased": 1, "queued": 2}
    ])
}

fn host(name: &str) -> Value {
    json!({"name": name, "source": "farm", "status": "online", "mode": "active",
           "plan": [{"pool": "iphone-17-ios-27-2", "count": 2}], "capacity": 6,
           "reachable": true, "devices": [], "busy": 0})
}

fn session(id: &str) -> Value {
    json!({"id": id, "team": "qa", "pool": "selenium-chrome", "engine": "chromium",
           "protocol": "webdriver", "state": "done", "pod": "pod-1", "client": "test",
           "createdMs": 1000, "startedMs": 2000, "endedMs": 32_000, "error": null,
           "artifacts": ["video.mp4"], "artifactPrefix": "qa/x"})
}

fn upload(headers: &HeaderMap, body: &[u8]) -> Response {
    let name = headers
        .get("x-filename")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if body.is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "empty", "the upload is empty");
    }
    let sha = format!("{:064x}", body.len());
    axum::Json(json!({"sha256": sha, "name": name, "size": body.len(),
                      "uploadedMs": 1, "ref": format!("hearth:app:{sha}")}))
    .into_response()
}

async fn new_session(
    State(farm): State<Farm>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    farm.record(&method, "/wd/hub/session", None, &headers, &body);
    if !authorized(&headers) {
        return w3c_error(
            StatusCode::UNAUTHORIZED,
            "session not created",
            "unknown API key",
        );
    }
    let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let caps = &req["capabilities"]["alwaysMatch"];
    if caps["browserName"] == "safari" {
        return w3c_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "session not created",
            "this farm has no \"safari\" browser",
        );
    }
    let id = if caps.get("platformName").is_some() {
        "dev1"
    } else {
        "web1"
    };
    value(json!({"sessionId": id, "capabilities": caps}))
}

async fn wd_command(
    State(farm): State<Farm>,
    method: Method,
    Path(params): Path<Vec<(String, String)>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let id = params.first().map(|(_, v)| v.clone()).unwrap_or_default();
    let rest = params.get(1).map(|(_, v)| v.clone()).unwrap_or_default();
    let path = if rest.is_empty() {
        format!("/wd/hub/session/{id}")
    } else {
        format!("/wd/hub/session/{id}/{rest}")
    };
    farm.record(&method, &path, None, &headers, &body);
    if id == "gone" {
        return w3c_error(
            StatusCode::NOT_FOUND,
            "invalid session id",
            "the session has ended",
        );
    }
    let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let parts: Vec<&str> = rest.split('/').collect();
    match (method.as_str(), parts.as_slice()) {
        ("DELETE", [""]) => value(Value::Null),
        ("POST", ["url"]) => value(Value::Null),
        ("GET", ["url"]) => value(json!("https://example.com/")),
        ("GET", ["title"]) => value(json!("Example Domain")),
        ("POST", ["element"]) if req["value"] == "#missing" => w3c_error(
            StatusCode::NOT_FOUND,
            "no such element",
            "no element matches #missing",
        ),
        ("POST", ["element"]) => value(json!({ ELEMENT: "el-1" })),
        ("POST", ["element", _, "click" | "clear" | "value"]) => value(Value::Null),
        ("GET", ["element", _, "text"]) => value(json!("x".repeat(30_000))),
        ("GET", ["screenshot"] | ["element", _, "screenshot"]) => value(json!(PNG_B64)),
        ("POST", ["execute", "sync"]) => value(json!({"answer": 42, "args": req["args"]})),
        ("POST", ["actions"]) => value(Value::Null),
        ("GET", ["source"]) => value(json!("<hierarchy><node text=\"Settings\"/></hierarchy>")),
        _ => w3c_error(StatusCode::NOT_FOUND, "unknown command", "no such command"),
    }
}
