//! How a browser pod talks to the farm: only through the gateway, with the pod's own token. The
//! pod holds no Redis or storage credentials, so a tenant who gets code running in it can reach
//! nothing beyond its own session.

use std::path::Path;

use anyhow::{Context, Result, bail};
use hearth_core::model::NO_VIDEO;
use serde::Deserialize;
use serde_json::json;

#[derive(Clone)]
pub struct Farm {
    base: String,
    token: String,
    http: reqwest::Client,
}

#[derive(Debug, Deserialize, Default)]
pub struct Beat {
    pub known: bool,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
}

/// What the gateway answers when it refuses: `{"error": {"code", "message"}}`.
#[derive(Debug, Deserialize, Default)]
struct Refusal {
    error: RefusalReason,
}

#[derive(Debug, Deserialize, Default)]
struct RefusalReason {
    code: String,
}

impl Farm {
    pub fn new(gateway_url: &str, token: &str) -> Result<Self> {
        Ok(Self {
            base: format!("{}/internal/node", gateway_url.trim_end_matches('/')),
            token: token.to_string(),
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .build()?,
        })
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.http
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .timeout(std::time::Duration::from_secs(30))
    }

    async fn check(resp: reqwest::Response, what: &str) -> Result<reqwest::Response> {
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("{what} failed ({status}): {body}")
    }

    pub async fn register(&self, addr: &str, node_token: &str) -> Result<()> {
        let resp = self
            .post("/register")
            .json(&json!({"addr": addr, "token": node_token}))
            .send()
            .await
            .context("cannot reach the gateway")?;
        Self::check(resp, "registering").await.map(|_| ())
    }

    pub async fn heartbeat(&self) -> Result<Beat> {
        let resp = self.post("/heartbeat").send().await?;
        Ok(Self::check(resp, "heartbeat").await?.json().await?)
    }

    pub async fn running(&self, session: &str) -> Result<()> {
        let resp = self
            .post(&format!("/sessions/{session}/running"))
            .send()
            .await?;
        Self::check(resp, "marking the session running")
            .await
            .map(|_| ())
    }

    pub async fn finish(&self, session: &str, error: Option<&str>) -> Result<()> {
        let resp = self
            .post(&format!("/sessions/{session}/finish"))
            .json(&json!({"error": error}))
            .send()
            .await?;
        Self::check(resp, "finishing the session").await.map(|_| ())
    }

    pub async fn retire(&self) -> Result<()> {
        let resp = self.post("/retire").send().await?;
        Self::check(resp, "retiring").await.map(|_| ())
    }

    /// Streams every non-empty regular file in `dir` to the session's artifacts. A file that fails
    /// does not keep the others back; the first failure is returned once all were tried.
    pub async fn upload_dir(&self, session: &str, dir: &Path) -> Result<Vec<String>> {
        let mut uploaded = Vec::new();
        let mut failed = None;
        let mut entries = tokio::fs::read_dir(dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let meta = entry.metadata().await?;
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            match self.upload(session, &name, &entry.path(), meta.len()).await {
                Ok(true) => uploaded.push(name),
                Ok(false) => {
                    tracing::debug!(%session, name, "the client wants no recording; not kept")
                }
                Err(e) => {
                    failed.get_or_insert(e);
                }
            }
        }
        uploaded.sort();
        failed.map_or(Ok(uploaded), Err)
    }

    /// Uploads one file. `false`: the farm does not want it, because the client turned the
    /// recording off.
    async fn upload(&self, session: &str, name: &str, path: &Path, len: u64) -> Result<bool> {
        let file = tokio::fs::File::open(path).await?;
        let resp = self
            .http
            .put(format!("{}/sessions/{session}/artifacts/{name}", self.base))
            .bearer_auth(&self.token)
            .header("content-length", len)
            .body(reqwest::Body::wrap_stream(
                tokio_util::io::ReaderStream::new(file),
            ))
            .send()
            .await
            .with_context(|| format!("uploading {name}"))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(true);
        }
        let body = resp.text().await.unwrap_or_default();
        let refused: Refusal = serde_json::from_str(&body).unwrap_or_default();
        if status == reqwest::StatusCode::CONFLICT && refused.error.code == NO_VIDEO {
            return Ok(false);
        }
        bail!("uploading {name} failed ({status}): {body}")
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::extract::Path as UrlPath;
    use axum::http::StatusCode;
    use axum::routing::put;

    use super::*;

    /// A gateway that wants no video and fails on `busy.log`.
    async fn gateway() -> Farm {
        let answer = |UrlPath((_, name)): UrlPath<(String, String)>| async move {
            match name.as_str() {
                "video.mp4" => (
                    StatusCode::CONFLICT,
                    json!({"error": {"code": "no_video", "message": "off"}}).to_string(),
                ),
                "busy.log" => (
                    StatusCode::CONFLICT,
                    json!({"error": {"code": "other", "message": "busy"}}).to_string(),
                ),
                _ => (StatusCode::CREATED, String::new()),
            }
        };
        let app = Router::new().route("/internal/node/sessions/{id}/artifacts/{name}", put(answer));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Farm::new(&url, "token").unwrap()
    }

    fn dir_with(names: &[&str]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hearth-upload-{}-{}",
            std::process::id(),
            names.len()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for name in names {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        dir
    }

    #[tokio::test]
    async fn an_unwanted_video_is_no_failure() {
        let dir = dir_with(&["video.mp4", "driver.log"]);
        let names = gateway().await.upload_dir("s1", &dir).await.unwrap();
        assert_eq!(names, ["driver.log"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_failed_upload_is_reported() {
        let dir = dir_with(&["video.mp4", "busy.log", "driver.log"]);
        let err = gateway().await.upload_dir("s1", &dir).await.unwrap_err();
        assert!(err.to_string().contains("busy.log"), "{err}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
