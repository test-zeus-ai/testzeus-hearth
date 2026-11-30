//! Who is calling: an API key, sent as a bearer token, an `x-hearth-key` header or a `token` query
//! parameter (Playwright's `connect` only lets some clients set a URL).

use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::request::Parts;
use hearth_core::auth::hash_key;

use crate::AppState;
use crate::error::ApiError;

/// The team an authenticated request belongs to.
#[derive(Debug, Clone)]
pub struct Team(pub String);

pub fn key_from_parts(parts: &Parts) -> Option<String> {
    if let Some(v) = parts
        .headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        && let Some(token) = v.strip_prefix("Bearer ")
    {
        return Some(token.trim().to_string());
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

impl FromRequestParts<AppState> for Team {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let Some(key) = key_from_parts(parts) else {
            return Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "missing_key",
                "send an API key as `Authorization: Bearer <key>` or `?token=<key>`",
            ));
        };
        match state.store.team_for_key_hash(&hash_key(&key)).await? {
            Some(team) => Ok(Team(team)),
            None => Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "bad_key",
                "this API key is not known to the farm",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    fn parts(req: Request<()>) -> Parts {
        req.into_parts().0
    }

    #[test]
    fn finds_the_key_in_header_bearer_or_query() {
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
        let p = parts(Request::get("/x?tokenx=1").body(()).unwrap());
        assert_eq!(key_from_parts(&p), None);
    }
}
