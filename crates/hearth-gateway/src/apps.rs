//! Apps for device sessions: uploaded once, then referenced as `hearth:app:<sha256>`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use futures::TryStreamExt;
use hearth_core::auth::random_token;
use hearth_core::devices::{APP_REF_PREFIX, AppRecord};
use hearth_core::model::NO_STORAGE;
use hearth_core::storage::artifact_prefix;
use hearth_core::store::{SessionRecord, now_ms};
use object_store::buffered::BufWriter;
use object_store::path::Path as ObjectPath;
use object_store::{ObjectStore, ObjectStoreExt};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::AppState;
use crate::auth::Team;
use crate::error::ApiError;

/// Largest app accepted.
const MAX_APP_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub fn app_path(sha: &str) -> ObjectPath {
    ObjectPath::from(format!("apps/{sha}"))
}

pub fn session_prefix(s: &SessionRecord) -> String {
    s.artifact_prefix
        .clone()
        .unwrap_or_else(|| artifact_prefix(&s.team, &s.id, s.created_ms))
}

fn valid_app_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.ends_with(".apk") || lower.ends_with(".zip") || lower.ends_with(".app.zip"))
        && name.len() <= 200
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b' '))
}

/// `POST /api/apps`: the raw app as the body, its file name in `x-filename`.
pub async fn upload(
    State(state): State<AppState>,
    team: Team,
    headers: HeaderMap,
    req: Request,
) -> Result<Json<AppRecord>, ApiError> {
    let name = headers
        .get("x-filename")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    if !valid_app_name(&name) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_app_name",
            "send the file name in `x-filename`: an .apk, or a .zip holding one simulator .app",
        ));
    }
    let objects = state.objects.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            NO_STORAGE,
            "the farm has no storage for apps",
        )
    })?;
    // Stream to a temporary object while hashing, then move it to its content address.
    let tmp = ObjectPath::from(format!("apps/tmp/{}", random_token(16)));
    let mut writer = BufWriter::new(objects.clone(), tmp.clone());
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut stream = req.into_body().into_data_stream();
    while let Some(chunk) = stream.try_next().await.map_err(|e| anyhow::anyhow!(e))? {
        size += chunk.len() as u64;
        if size > MAX_APP_BYTES {
            let _ = writer.abort().await;
            return Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "apps are limited to 2 GiB",
            ));
        }
        hasher.update(&chunk);
        writer
            .write_all(&chunk)
            .await
            .map_err(|e| anyhow::anyhow!(e))?;
    }
    writer.shutdown().await.map_err(|e| anyhow::anyhow!(e))?;
    if size == 0 {
        let _ = objects.delete(&tmp).await;
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "empty",
            "the upload was empty",
        ));
    }
    let sha = hex::encode(hasher.finalize());
    objects
        .rename(&tmp, &app_path(&sha))
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    let record = AppRecord {
        r#ref: format!("{APP_REF_PREFIX}{sha}"),
        sha256: sha,
        name,
        size,
        uploaded_ms: now_ms(),
    };
    state.store.save_app(&team.0, &record).await?;
    tracing::info!(team = %team.0, app = %record.name, sha = %record.sha256, size, "app uploaded");
    Ok(Json(record))
}

/// `GET /api/apps`.
pub async fn list(
    State(state): State<AppState>,
    team: Team,
) -> Result<Json<Vec<AppRecord>>, ApiError> {
    Ok(Json(state.store.apps(&team.0).await?))
}

/// Largest artifact accepted from a pod or agent.
const MAX_ARTIFACT_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Artifact names: letters, digits, '.', '-' and '_', not starting with a dot.
pub fn safe_artifact_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Takes an upload nobody keeps, and returns `e` as the answer to it. Answering earlier would reset
/// the connection under a sender that is still writing, and it would never see the answer.
pub async fn refuse(body: axum::body::Body, e: ApiError) -> ApiError {
    let mut stream = body.into_data_stream();
    let mut size = 0;
    while let Ok(Some(chunk)) = stream.try_next().await {
        size += chunk.len() as u64;
        if size > MAX_ARTIFACT_BYTES {
            break;
        }
    }
    e
}

/// Streams an artifact into the session's storage prefix and lists it on the session.
pub async fn store_artifact(
    state: &AppState,
    s: &SessionRecord,
    name: &str,
    body: axum::body::Body,
) -> Result<(), ApiError> {
    if !safe_artifact_name(name) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_name",
            "artifact names are letters, digits, '.', '-' and '_'",
        ));
    }
    let Some(objects) = &state.objects else {
        let none = ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            NO_STORAGE,
            "the farm has no artifact storage",
        );
        return Err(refuse(body, none).await);
    };
    let prefix = session_prefix(s);
    let path = ObjectPath::from(format!("{prefix}/{name}"));
    let size = write_object(objects.clone(), path, body).await?;
    state
        .store
        .add_session_artifact(&s.id, &prefix, name)
        .await?;
    tracing::info!(session = %s.id, artifact = %name, size, "artifact stored");
    Ok(())
}

/// Streams `body` to `path` and returns its size.
async fn write_object(
    objects: Arc<dyn ObjectStore>,
    path: ObjectPath,
    body: axum::body::Body,
) -> Result<u64, ApiError> {
    let mut writer = BufWriter::new(objects, path);
    let mut stream = body.into_data_stream();
    let mut size = 0u64;
    let copied: Result<(), ApiError> = async {
        while let Some(chunk) = stream.try_next().await.map_err(|e| anyhow::anyhow!(e))? {
            size += chunk.len() as u64;
            if size > MAX_ARTIFACT_BYTES {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "too_large",
                    "artifact too large",
                ));
            }
            writer
                .write_all(&chunk)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
        }
        Ok(())
    }
    .await;
    if let Err(e) = copied {
        let _ = writer.abort().await;
        return Err(e);
    }
    // A writer that failed to shut down must not be aborted: that panics.
    writer.shutdown().await.map_err(|e| anyhow::anyhow!(e))?;
    Ok(size)
}

#[cfg(test)]
mod tests {
    use object_store::RetryConfig;
    use object_store::aws::AmazonS3Builder;
    use object_store::memory::InMemory;

    use super::*;

    #[tokio::test]
    async fn a_store_that_is_down_is_an_error() {
        let down = AmazonS3Builder::new()
            .with_endpoint("http://127.0.0.1:1")
            .with_allow_http(true)
            .with_bucket_name("b")
            .with_access_key_id("k")
            .with_secret_access_key("s")
            .with_retry(RetryConfig {
                max_retries: 0,
                ..Default::default()
            })
            .build()
            .unwrap();
        let err = write_object(Arc::new(down), "a/video.mp4".into(), "frames".into())
            .await
            .unwrap_err();
        assert_eq!(err.status, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn a_file_is_stored_whole() {
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let size = write_object(store.clone(), "a/video.mp4".into(), "frames".into()).await;
        assert_eq!(size.unwrap(), 6);
        let got = store.get(&"a/video.mp4".into()).await.unwrap();
        assert_eq!(got.bytes().await.unwrap(), "frames");
    }

    #[tokio::test]
    async fn a_refusal_reaches_a_sender_with_a_big_file() {
        let none = || ApiError::new(StatusCode::SERVICE_UNAVAILABLE, NO_STORAGE, "no storage");
        let app = axum::Router::new().route(
            "/",
            axum::routing::put(
                move |body: axum::body::Body| async move { refuse(body, none()).await },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        let chunk = axum::body::Bytes::from(vec![0; 64 * 1024]);
        for _ in 0..20 {
            let chunks = vec![chunk.clone(); 800];
            let chunks = chunks.into_iter().map(Ok::<_, std::io::Error>);
            let body = reqwest::Body::wrap_stream(futures::stream::iter(chunks));
            let resp = reqwest::Client::new().put(&url).body(body).send().await;
            assert_eq!(resp.unwrap().status(), 503);
        }
    }

    #[test]
    fn accepts_only_app_files() {
        assert!(valid_app_name("demo.apk"));
        assert!(valid_app_name("Demo.app.zip"));
        assert!(!valid_app_name("demo.ipa"));
        assert!(!valid_app_name("../demo.apk"));
        assert!(!valid_app_name(".apk"));
    }
}
