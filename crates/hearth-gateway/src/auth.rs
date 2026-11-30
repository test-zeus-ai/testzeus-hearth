//! Who is calling. Runners send an API key: as a bearer token, as the password of HTTP basic auth
//! (what Selenium and Appium clients do with `http://user:key@host/wd/hub`), as an
//! `x-hearth-key` header, or as a `token` query parameter (some Playwright clients can only set a
//! URL). People in the web UI sign in once with a key and then carry an HttpOnly cookie.

use axum::Json;
use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use hearth_core::auth::hash_key;
use serde::Deserialize;
use serde_json::json;

use crate::AppState;
use crate::error::ApiError;

pub const COOKIE: &str = "hearth_session";
const UI_SESSION_SECS: u64 = 12 * 3600;

/// The team an authenticated request belongs to.
#[derive(Debug, Clone)]
pub struct Team(pub String);

pub fn key_from_parts(parts: &Parts) -> Option<String> {
    let header_str = |name| {
        parts
            .headers
            .get(name)
            .and_then(|v: &HeaderValue| v.to_str().ok())
    };
    if let Some(v) = header_str(header::AUTHORIZATION) {
        if let Some(token) = v.strip_prefix("Bearer ") {
            return Some(token.trim().to_string());
        }
        if let Some(b64) = v.strip_prefix("Basic ")
            && let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64.trim())
            && let Ok(text) = String::from_utf8(raw)
            && let Some((_, password)) = text.split_once(':')
        {
            return Some(password.to_string());
        }
    }
    if let Some(v) = parts
        .headers
        .get("x-hearth-key")
        .and_then(|v| v.to_str().ok())
    {
        return Some(v.trim().to_string());
    }
    parts.uri.query().and_then(|q| {
        q.split('&')
            .filter_map(|kv| kv.split_once('='))
            .find(|(k, _)| *k == "token")
            .map(|(_, v)| v.to_string())
    })
}

pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

fn unauthorized(code: &'static str, message: &str) -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, code, message)
}

impl FromRequestParts<AppState> for Team {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        if let Some(key) = key_from_parts(parts) {
            return match state.store.team_for_key_hash(&hash_key(&key)).await? {
                Some(team) => Ok(Team(team)),
                None => Err(unauthorized(
                    "bad_key",
                    "this API key is not known to the farm",
                )),
            };
        }
        if let Some(id) = cookie_value(&parts.headers, COOKIE)
            && let Some(team) = state.store.ui_session_team(&id).await?
        {
            // A cookie rides along on any request to this host; changes and live control
            // must come from the UI's own pages.
            let mutating = parts.method != axum::http::Method::GET
                || parts.headers.contains_key(header::UPGRADE);
            if mutating && !same_origin(&parts.headers) {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "cross_origin",
                    "this request must come from the farm's own UI",
                ));
            }
            return Ok(Team(team));
        }
        Err(unauthorized(
            "missing_key",
            "send an API key as `Authorization: Bearer <key>`, basic auth, or `?token=<key>`",
        ))
    }
}

/// True when the browser says the request came from a page on this same host.
pub fn same_origin(headers: &HeaderMap) -> bool {
    if let Some(site) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        return site == "same-origin";
    }
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    match (host, origin) {
        (Some(h), Some(o)) => o
            .split_once("://")
            .is_some_and(|(_, rest)| rest.trim_end_matches('/') == h),
        _ => false,
    }
}

/// For commands on an existing W3C session: a key, if sent, must be valid; without one the
/// session id itself is the credential (Selenium and Appium clients often send the key only when
/// creating the session). Session ids are long and random.
pub struct SessionCaller(pub Option<Team>);

impl FromRequestParts<AppState> for SessionCaller {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        if key_from_parts(parts).is_none() && cookie_value(&parts.headers, COOKIE).is_none() {
            return Ok(SessionCaller(None));
        }
        Team::from_request_parts(parts, state)
            .await
            .map(|t| SessionCaller(Some(t)))
            .map_err(|e| crate::webdriver::w3c_from(e, "invalid session id"))
    }
}

/// Like [`Team`], but a failure is a W3C error and is decided before the body is read.
pub struct W3cTeam(pub Team);

impl FromRequestParts<AppState> for W3cTeam {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        Team::from_request_parts(parts, state)
            .await
            .map(W3cTeam)
            .map_err(|e| crate::webdriver::w3c_from(e, "session not created"))
    }
}

#[derive(Deserialize)]
pub struct Login {
    key: String,
}

/// `POST /api/auth/login {key}`: signs the browser in with an HttpOnly cookie.
pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Login>,
) -> Result<Response, ApiError> {
    let Some(team) = state.store.team_for_key_hash(&hash_key(&body.key)).await? else {
        return Err(unauthorized(
            "bad_key",
            "this API key is not known to the farm",
        ));
    };
    let id = state
        .store
        .create_ui_session(&team, UI_SESSION_SECS)
        .await?;
    let secure = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|p| p == "https");
    let cookie = format!(
        "{COOKIE}={id}; Path=/; HttpOnly; SameSite=Strict; Max-Age={UI_SESSION_SECS}{}",
        if secure { "; Secure" } else { "" }
    );
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "team": team })),
    )
        .into_response())
}

/// `POST /api/auth/logout`.
pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if let Some(id) = cookie_value(&headers, COOKIE) {
        state.store.delete_ui_session(&id).await?;
    }
    let cookie = format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0");
    Ok(([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    fn parts(req: Request<()>) -> Parts {
        req.into_parts().0
    }

    #[test]
    fn finds_the_key_in_every_supported_place() {
        let p = parts(
            Request::get("/x")
                .header("authorization", "Bearer k1")
                .body(())
                .unwrap(),
        );
        assert_eq!(key_from_parts(&p).as_deref(), Some("k1"));
        let p = parts(
            Request::get("/x")
                .header("x-hearth-key", "k2")
                .body(())
                .unwrap(),
        );
        assert_eq!(key_from_parts(&p).as_deref(), Some("k2"));
        let p = parts(Request::get("/x?a=1&token=k3").body(()).unwrap());
        assert_eq!(key_from_parts(&p).as_deref(), Some("k3"));
        // "team:k4" in base64.
        let p = parts(
            Request::get("/x")
                .header("authorization", "Basic dGVhbTprNA==")
                .body(())
                .unwrap(),
        );
        assert_eq!(key_from_parts(&p).as_deref(), Some("k4"));
        let p = parts(Request::get("/x?tokenx=1").body(()).unwrap());
        assert_eq!(key_from_parts(&p), None);
    }

    #[test]
    fn same_origin_uses_fetch_metadata_then_origin() {
        let mut h = HeaderMap::new();
        h.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!same_origin(&h));
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("farm.example.com"));
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://farm.example.com"),
        );
        assert!(same_origin(&h));
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example.com"),
        );
        assert!(!same_origin(&h));
    }

    #[test]
    fn reads_one_cookie_among_many() {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("a=1; hearth_session=xyz; b=2"),
        );
        assert_eq!(cookie_value(&h, COOKIE).as_deref(), Some("xyz"));
        assert_eq!(cookie_value(&h, "missing"), None);
    }
}
