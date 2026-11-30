//! The gateway side of browser pods. Pods hold no farm credentials: each has its own token from
//! the operator, and every call here is limited to that pod and the session it was given.

use axum::Json;
use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use hearth_core::auth::hash_key;
use hearth_core::model::SessionState;
use hearth_core::store::{PodInfo, now_ms};
use serde::Deserialize;
use serde_json::json;

use crate::AppState;
use crate::error::ApiError;

/// A browser pod, identified by its token.
pub struct NodePod {
    pub pool: String,
    pub name: String,
}

impl FromRequestParts<AppState> for NodePod {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .ok_or_else(|| {
                ApiError::new(
                    StatusCode::UNAUTHORIZED,
                    "missing_token",
                    "pods send `Authorization: Bearer <pod token>`",
                )
            })?;
        match state.store.pod_for_token_hash(&hash_key(token)).await? {
            Some((pool, name)) => Ok(NodePod { pool, name }),
            None => Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "bad_token",
                "this pod token is not known",
            )),
        }
    }
}

#[derive(Deserialize)]
pub struct Register {
    /// `host:port` where the gateway reaches the pod.
    addr: String,
    /// Secret the gateway presents to the pod.
    token: String,
}

/// `POST /internal/node/register`: a fresh pod offers itself. A pod that already served a
/// session is refused, so a tenant cannot keep a pod for the next one.
pub async fn register(
    State(state): State<AppState>,
    pod: NodePod,
    Json(body): Json<Register>,
) -> Result<Response, ApiError> {
    if state.store.pod_used(&pod.name).await? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "used",
            "this pod already served a session",
        ));
    }
    if let Some(existing) = state.store.pod(&pod.name).await?
        && existing.state != "ready"
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "busy",
            "this pod is not idle",
        ));
    }
    let port_ok = body
        .addr
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok());
    if !port_ok || body.token.len() < 32 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_registration",
            "addr must be host:port and token at least 32 characters",
        ));
    }
    state
        .store
        .register_pod(&PodInfo {
            name: pod.name.clone(),
            pool: pod.pool.clone(),
            addr: body.addr,
            token: body.token,
            state: "ready".into(),
            session: None,
            heartbeat_ms: now_ms(),
        })
        .await?;
    tracing::info!(pod = %pod.name, pool = %pod.pool, "pod registered");
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /internal/node/heartbeat` → `{known, state, session}`.
pub async fn heartbeat(State(state): State<AppState>, pod: NodePod) -> Result<Response, ApiError> {
    let known = state.store.heartbeat_pod(&pod.name).await?;
    let record = if known {
        state.store.pod(&pod.name).await?
    } else {
        None
    };
    Ok(Json(json!({
        "known": known,
        "state": record.as_ref().map(|p| p.state.clone()),
        "session": record.and_then(|p| p.session),
    }))
    .into_response())
}

/// The session the pod was given, if it is `id`.
async fn own_session(
    state: &AppState,
    pod: &NodePod,
    id: &str,
) -> Result<hearth_core::store::SessionRecord, ApiError> {
    let given = state.store.pod(&pod.name).await?.and_then(|p| p.session);
    if given.as_deref() != Some(id) {
        return Err(ApiError::not_found("session"));
    }
    state
        .store
        .session(id)
        .await?
        .ok_or_else(|| ApiError::not_found("session"))
}

/// `POST /internal/node/sessions/{id}/running`.
pub async fn running(
    State(state): State<AppState>,
    pod: NodePod,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    own_session(&state, &pod, &id).await?;
    state
        .store
        .update_session(
            &id,
            &[
                ("state", SessionState::Running.as_str().into()),
                ("startedMs", now_ms().to_string()),
            ],
        )
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `PUT /internal/node/sessions/{id}/artifacts/{name}`.
pub async fn artifact(
    State(state): State<AppState>,
    pod: NodePod,
    Path((id, name)): Path<(String, String)>,
    req: Request,
) -> Result<Response, ApiError> {
    let s = own_session(&state, &pod, &id).await?;
    crate::apps::store_artifact(&state, &s, &name, req.into_body()).await?;
    Ok(StatusCode::CREATED.into_response())
}

#[derive(Deserialize, Default)]
pub struct Finish {
    #[serde(default)]
    error: Option<String>,
}

/// `POST /internal/node/sessions/{id}/finish`: records the outcome and frees the team's slot.
pub async fn finish(
    State(state): State<AppState>,
    pod: NodePod,
    Path(id): Path<String>,
    Json(body): Json<Finish>,
) -> Result<Response, ApiError> {
    let s = own_session(&state, &pod, &id).await?;
    if !matches!(s.state.as_str(), "done" | "failed") {
        let st = if body.error.is_some() {
            SessionState::Failed
        } else {
            SessionState::Done
        };
        let mut fields = vec![
            ("state", st.as_str().to_string()),
            ("endedMs", now_ms().to_string()),
        ];
        if let Some(e) = body.error {
            fields.push(("error", e.chars().take(500).collect()));
        }
        state.store.update_session(&id, &fields).await?;
        state.store.release_team_slot(&s.team).await?;
    }
    state.store.finish_pod(&pod.pool, &pod.name).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /internal/node/retire`: an idle pod is shutting down.
pub async fn retire(State(state): State<AppState>, pod: NodePod) -> Result<Response, ApiError> {
    if state.store.retire_ready(&pod.pool, &pod.name).await? {
        state.store.finish_pod(&pod.pool, &pod.name).await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}
