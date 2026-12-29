//! The JSON API used by the CLI and the UI. Every route is scoped to the caller's team.

use std::ops::Range;

use axum::Json;
use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::TryStreamExt;
use hearth_core::store::{Notice, PoolCounts, PoolDemand, SessionRecord, now_ms};
use object_store::path::Path as ObjectPath;
use object_store::{GetOptions, GetRange, ObjectStore, ObjectStoreExt};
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
    /// Sessions announced with `prepare` that have not started; left out when there are none.
    #[serde(skip_serializing_if = "is_zero")]
    expected: u64,
    /// How long the longest-waiting client has waited; a pool short of devices or browsers.
    #[serde(skip_serializing_if = "Option::is_none")]
    oldest_wait_secs: Option<u64>,
}

/// `GET /api/pools`: browser pools, then device pools.
pub async fn pools(
    State(state): State<AppState>,
    _team: Team,
) -> Result<Json<Vec<PoolView>>, ApiError> {
    let (browsers, devices) = futures::try_join!(state.store.pools(), state.store.device_pools())?;
    let names: Vec<&str> = browsers
        .iter()
        .map(|p| p.name.as_str())
        .chain(devices.iter().map(|p| p.name.as_str()))
        .collect();
    let demands = state.store.pool_demands(&names).await?;
    let wait_secs = |d: &PoolDemand| {
        d.oldest_waiter_ms
            .map(|t| now_ms().saturating_sub(t) / 1000)
    };
    let (for_browsers, for_devices) = demands.split_at(browsers.len());
    let mut out = Vec::with_capacity(names.len());
    for (p, d) in browsers.into_iter().zip(for_browsers) {
        out.push(PoolView {
            counts: d.counts,
            expected: d.expected,
            oldest_wait_secs: wait_secs(d),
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
    for (p, d) in devices.into_iter().zip(for_devices) {
        out.push(PoolView {
            counts: d.counts,
            expected: d.expected,
            oldest_wait_secs: wait_secs(d),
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

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Longest that one notice may keep browsers ready.
const MAX_PREPARE_SECS: u64 = 900;

/// `POST /api/pools/{name}/prepare`: sessions the client is about to open.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prepare {
    sessions: u32,
    /// How long the notice counts.
    #[serde(default = "default_prepare_secs")]
    seconds: u64,
    /// Names the notice, so that sending it again replaces it.
    id: Option<String>,
}

fn default_prepare_secs() -> u64 {
    300
}

#[derive(Debug, Serialize)]
pub struct Prepared {
    pool: String,
    id: String,
    /// How many sessions the farm gets browsers ready for, after the pool's and team's limits.
    sessions: u64,
    seconds: u64,
}

fn bad_prepare(why: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_prepare", why)
}

impl Prepare {
    /// The notice's id, made up if the client gave none. Refuses what makes no sense.
    fn checked_id(&self) -> Result<String, ApiError> {
        if !(1..=MAX_PREPARE_SECS).contains(&self.seconds) {
            return Err(bad_prepare(format!(
                "seconds must be 1 to {MAX_PREPARE_SECS}; send the notice again to keep it longer"
            )));
        }
        match &self.id {
            Some(id)
                if !id.is_empty()
                    && id.len() <= 64
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) =>
            {
                Ok(id.clone())
            }
            Some(_) => Err(bad_prepare(
                "id must be 1 to 64 letters, digits, '-', '_' or '.'",
            )),
            None if self.sessions == 0 => Err(bad_prepare(
                "sessions must be at least 1; to withdraw a notice, send its id with 0",
            )),
            None => Ok(hearth_core::auth::random_token(8)),
        }
    }
}

/// A heads-up: gets browsers ready for sessions that are about to be opened. It reserves nothing
/// and is never needed: clients connect as always.
pub async fn prepare(
    State(state): State<AppState>,
    team: Team,
    Path(name): Path<String>,
    body: Result<Json<Prepare>, JsonRejection>,
) -> Result<(StatusCode, Json<Prepared>), ApiError> {
    let Json(ask) = body.map_err(|e| bad_prepare(e.body_text()))?;
    let id = ask.checked_id()?;
    let pools = state.store.pools().await?;
    let pool = pools
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| ApiError::not_found("browser pool"))?;
    let other_pools: Vec<&str> = pools
        .iter()
        .map(|p| p.name.as_str())
        .filter(|n| *n != name)
        .collect();
    let team_cap = match state.store.team_limit(&team.0).await? {
        0 => u32::MAX, // no limit of its own
        max => max,
    };
    let sessions = state
        .store
        .expect_sessions(
            &name,
            &Notice {
                team: &team.0,
                id: &id,
                sessions: u64::from(ask.sessions),
                ttl_ms: ask.seconds * 1000,
                team_cap: u64::from(team_cap),
                pool_cap: u64::from(pool.max_sessions),
                other_pools: &other_pools,
            },
        )
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(Prepared {
            pool: name,
            id,
            sessions,
            seconds: ask.seconds,
        }),
    ))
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
    let (active_sessions, max_sessions, admin) = futures::try_join!(
        state.store.team_active(&team.0),
        state.store.team_limit(&team.0),
        state.store.is_admin(&team.0),
    )?;
    Ok(Json(Me {
        active_sessions,
        max_sessions,
        admin,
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

/// Streams one artifact from object storage: all of it, or the part a `Range` header asks for, so
/// a player can seek in a recording without downloading it first.
pub async fn artifact(
    State(state): State<AppState>,
    team: Team,
    Path((id, name)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let s = own_session(&state, &team, &id).await?;
    let (Some(objects), Some(prefix)) = (&state.objects, &s.artifact_prefix) else {
        return Err(ApiError::not_found("artifact"));
    };
    if !s.artifacts.iter().any(|a| a == &name) {
        return Err(ApiError::not_found("artifact"));
    }
    let path = ObjectPath::from(format!("{prefix}/{name}"));
    stream_object(
        objects.as_ref(),
        &path,
        &name,
        asked_range(&method, &headers),
    )
    .await
}

async fn stream_object(
    objects: &dyn ObjectStore,
    path: &ObjectPath,
    name: &str,
    asked: Option<AskedRange>,
) -> Result<Response, ApiError> {
    let mut options = GetOptions::default();
    if let Some(asked) = asked {
        let size = objects
            .head(path)
            .await
            .map_err(|e| anyhow::anyhow!(e))?
            .size;
        let Some(range) = asked.within(size) else {
            return Ok((
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{size}"))],
            )
                .into_response());
        };
        options.range = Some(GetRange::Bounded(range));
    }
    let partial = options.range.is_some();
    let got = objects
        .get_opts(path, options)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    let (size, range) = (got.meta.size, got.range.clone());
    let stream = got.into_stream().map_err(std::io::Error::other);
    let mut resp = (
        [
            (header::CONTENT_TYPE, content_type(name).to_string()),
            (
                header::CONTENT_LENGTH,
                (range.end - range.start).to_string(),
            ),
            (header::ACCEPT_RANGES, "bytes".to_string()),
            (header::CACHE_CONTROL, "private, max-age=3600".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CONTENT_DISPOSITION, disposition(name)),
        ],
        Body::from_stream(stream),
    )
        .into_response();
    if partial {
        *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
        let value = format!("bytes {}-{}/{size}", range.start, range.end - 1);
        resp.headers_mut().insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&value).map_err(|e| anyhow::anyhow!(e))?,
        );
    }
    Ok(resp)
}

/// One byte range as a client wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AskedRange {
    /// `bytes=first-` or `bytes=first-last` (inclusive).
    From(u64, Option<u64>),
    /// `bytes=-n`: the last `n` bytes.
    Last(u64),
}

impl AskedRange {
    fn parse(value: &str) -> Option<Self> {
        let (first, last) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
        if first.is_empty() {
            return last.parse().ok().map(Self::Last);
        }
        let first = first.parse().ok()?;
        if last.is_empty() {
            return Some(Self::From(first, None));
        }
        let last = last.parse().ok()?;
        (first <= last).then_some(Self::From(first, Some(last)))
    }

    /// The bytes to send of an object this size; None when there are none.
    fn within(self, size: u64) -> Option<Range<u64>> {
        let range = match self {
            Self::From(first, last) => first..last.map_or(size, |l| l.saturating_add(1).min(size)),
            Self::Last(n) => size.saturating_sub(n)..size,
        };
        (range.start < range.end).then_some(range)
    }
}

/// The range to answer with. Anything else a client may send (several ranges, other units, a
/// condition on a validator we never gave out) gets the whole artifact, as HTTP allows. So does
/// `HEAD`, where `Range` has no meaning.
fn asked_range(method: &Method, headers: &HeaderMap) -> Option<AskedRange> {
    if method != Method::GET || headers.contains_key(header::IF_RANGE) {
        return None;
    }
    AskedRange::parse(headers.get(header::RANGE)?.to_str().ok()?)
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
    use serde_json::json;

    use super::*;

    #[test]
    fn a_heads_up_needs_sensible_values() {
        let ask = |v: serde_json::Value| serde_json::from_value::<Prepare>(v).unwrap();
        let id = |v| ask(v).checked_id();
        assert_eq!(
            id(json!({"sessions": 4, "id": "run-42"})).unwrap(),
            "run-42"
        );
        assert!(!id(json!({"sessions": 1})).unwrap().is_empty());
        // Withdrawing needs a name.
        assert!(id(json!({"sessions": 0, "id": "run-42"})).is_ok());
        for bad in [
            json!({"sessions": 0}),
            json!({"sessions": 1, "seconds": 0}),
            json!({"sessions": 1, "seconds": 901}),
            json!({"sessions": 1, "id": ""}),
            json!({"sessions": 1, "id": "a|b"}),
            json!({"sessions": 1, "id": "x".repeat(65)}),
        ] {
            assert_eq!(id(bad.clone()).unwrap_err().code, "bad_prepare", "{bad}");
        }
        // A misspelled field is refused, not ignored.
        assert!(serde_json::from_value::<Prepare>(json!({"sessions": 1, "second": 5})).is_err());
    }

    #[test]
    fn parses_single_byte_ranges_only() {
        let p = AskedRange::parse;
        assert_eq!(p("bytes=0-"), Some(AskedRange::From(0, None)));
        assert_eq!(p("bytes=2-5"), Some(AskedRange::From(2, Some(5))));
        assert_eq!(p("bytes=-4"), Some(AskedRange::Last(4)));
        for whole in ["bytes=5-2", "bytes=0-1,4-5", "items=0-1", "bytes=-", "x"] {
            assert_eq!(p(whole), None, "{whole}");
        }
    }

    #[test]
    fn ranges_are_cut_to_the_object() {
        assert_eq!(AskedRange::From(2, Some(99)).within(10), Some(2..10));
        assert_eq!(AskedRange::From(0, Some(u64::MAX)).within(10), Some(0..10));
        assert_eq!(AskedRange::Last(99).within(10), Some(0..10));
        assert_eq!(AskedRange::From(10, None).within(10), None);
        assert_eq!(AskedRange::Last(0).within(10), None);
        assert_eq!(AskedRange::From(0, None).within(0), None);
    }

    async fn fetch(method: Method, range: Option<&str>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let store = object_store::memory::InMemory::new();
        let path = ObjectPath::from("t/video.mp4");
        store.put(&path, "0123456789".into()).await.unwrap();
        let mut h = HeaderMap::new();
        if let Some(r) = range {
            h.insert(header::RANGE, r.parse().unwrap());
        }
        let resp = stream_object(&store, &path, "video.mp4", asked_range(&method, &h))
            .await
            .unwrap_or_else(|e| panic!("{}", e.message));
        let (parts, body) = resp.into_parts();
        let body = axum::body::to_bytes(body, 1024).await.unwrap().to_vec();
        (parts.status, parts.headers, body)
    }

    #[tokio::test]
    async fn an_artifact_is_sent_whole_or_in_part() {
        let (status, h, body) = fetch(Method::GET, None).await;
        assert_eq!(
            (status, body.as_slice()),
            (StatusCode::OK, &b"0123456789"[..])
        );
        assert_eq!(h[header::CONTENT_LENGTH], "10");
        assert_eq!(h[header::ACCEPT_RANGES], "bytes");
        assert!(!h.contains_key(header::CONTENT_RANGE));

        let (status, h, body) = fetch(Method::GET, Some("bytes=2-5")).await;
        assert_eq!(
            (status, body.as_slice()),
            (StatusCode::PARTIAL_CONTENT, &b"2345"[..])
        );
        assert_eq!(h[header::CONTENT_RANGE], "bytes 2-5/10");
        assert_eq!(h[header::CONTENT_LENGTH], "4");
        assert_eq!(h[header::CONTENT_TYPE], "video/mp4");

        let (status, h, _) = fetch(Method::GET, Some("bytes=10-")).await;
        assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(h[header::CONTENT_RANGE], "bytes */10");

        // HEAD asks about the whole file, whatever range came with it.
        let (status, h, _) = fetch(Method::HEAD, Some("bytes=2-5")).await;
        assert_eq!(
            (status, &h[header::CONTENT_LENGTH]),
            (StatusCode::OK, &HeaderValue::from_static("10"))
        );

        // Several ranges at once: the whole file.
        assert_eq!(
            fetch(Method::GET, Some("bytes=0-1,4-5")).await.0,
            StatusCode::OK
        );
    }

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
