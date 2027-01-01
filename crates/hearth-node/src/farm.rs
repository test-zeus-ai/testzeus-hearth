//! How a browser pod talks to the farm: only through the gateway, with the pod's own token. The
//! pod holds no Redis or storage credentials, so a tenant who gets code running in it can reach
//! nothing beyond its own session.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use futures::TryStreamExt;
use hearth_core::upload::{Answer, Policy, Progress, Uploaded, upload};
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

/// What became of a session's files.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Uploads {
    pub stored: Vec<String>,
    /// One sentence for each file that was lost.
    pub lost: Vec<String>,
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

    /// Records how the session ended. `artifact_error` says which of its files were lost; a
    /// gateway older than this pod ignores it.
    pub async fn finish(
        &self,
        session: &str,
        error: Option<&str>,
        artifact_error: Option<&str>,
    ) -> Result<()> {
        let mut body = json!({"error": error});
        if let Some(lost) = artifact_error {
            body["artifactError"] = json!(lost);
        }
        let resp = self
            .post(&format!("/sessions/{session}/finish"))
            .json(&body)
            .send()
            .await?;
        Self::check(resp, "finishing the session").await.map(|_| ())
    }

    pub async fn retire(&self) -> Result<()> {
        let resp = self.post("/retire").send().await?;
        Self::check(resp, "retiring").await.map(|_| ())
    }

    /// Streams every non-empty regular file in `dir` to the session's artifacts. A file that fails
    /// does not keep the others back.
    pub async fn upload_dir(&self, session: &str, dir: &Path) -> Uploads {
        let mut uploads = Uploads::default();
        let files = match files_in(dir).await {
            Ok(files) => files,
            Err(e) => {
                tracing::error!(%session, error = %format!("{e:#}"), "cannot read the session's files");
                uploads
                    .lost
                    .push("the session's files could not be read".into());
                return uploads;
            }
        };
        for (name, path, len) in files {
            let sent = upload(Policy::default(), &name, len, |progress| {
                self.send_file(session, &name, &path, len, progress)
            });
            match sent.await {
                Ok(Uploaded::Stored) => uploads.stored.push(name),
                Ok(Uploaded::NotKept) => {
                    tracing::info!(%session, name, "the farm keeps no such file")
                }
                Err(lost) => uploads.lost.push(lost),
            }
        }
        uploads
    }

    async fn send_file(
        &self,
        session: &str,
        name: &str,
        path: &Path,
        len: u64,
        progress: Progress,
    ) -> Result<Answer> {
        let file = tokio::fs::File::open(path).await?;
        let body = tokio_util::io::ReaderStream::new(file)
            .inspect_ok(move |chunk| progress.sent(chunk.len()));
        let resp = self
            .http
            .put(format!("{}/sessions/{session}/artifacts/{name}", self.base))
            .bearer_auth(&self.token)
            .header("content-length", len)
            .body(reqwest::Body::wrap_stream(body))
            .send()
            .await?;
        Ok(Answer {
            status: resp.status().as_u16(),
            body: resp.text().await.unwrap_or_default(),
        })
    }
}

/// The non-empty regular files in `dir`, by name: name, path and size.
async fn files_in(dir: &Path) -> Result<Vec<(String, PathBuf, u64)>> {
    let mut files = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let meta = entry.metadata().await?;
        if meta.is_file() && meta.len() > 0 {
            let name = entry.file_name().to_string_lossy().into_owned();
            files.push((name, entry.path(), meta.len()));
        }
    }
    files.sort();
    Ok(files)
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

    fn dir_with(names: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for name in names {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        dir
    }

    #[tokio::test]
    async fn an_unwanted_video_is_no_failure() {
        let dir = dir_with(&["video.mp4", "driver.log"]);
        let got = gateway().await.upload_dir("s1", dir.path()).await;
        assert_eq!(got.stored, ["driver.log"]);
        assert!(got.lost.is_empty(), "{got:?}");
    }

    #[tokio::test]
    async fn a_failed_upload_is_reported_and_the_others_are_kept() {
        let dir = dir_with(&["busy.log", "driver.log", "empty.log"]);
        std::fs::write(dir.path().join("empty.log"), "").unwrap();
        let got = gateway().await.upload_dir("s1", dir.path()).await;
        assert_eq!(got.stored, ["driver.log"]);
        assert_eq!(got.lost, ["busy.log was not saved: busy (409)"]);
    }

    #[tokio::test]
    async fn files_that_cannot_be_read_are_reported() {
        let dir = dir_with(&[]);
        let gone = dir.path().join("gone");
        let got = gateway().await.upload_dir("s1", &gone).await;
        assert_eq!(got.lost, ["the session's files could not be read"]);
    }
}
