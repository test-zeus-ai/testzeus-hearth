//! How a browser pod talks to the farm: only through the gateway, with the pod's own token. The
//! pod holds no Redis or storage credentials, so a tenant who gets code running in it can reach
//! nothing beyond its own session.

use std::path::Path;

use anyhow::{Context, Result, bail};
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

    /// Streams every non-empty regular file in `dir` to the session's artifacts.
    pub async fn upload_dir(&self, session: &str, dir: &Path) -> Result<Vec<String>> {
        let mut uploaded = Vec::new();
        let mut entries = tokio::fs::read_dir(dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let meta = entry.metadata().await?;
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let file = tokio::fs::File::open(entry.path()).await?;
            let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(file));
            let resp = self
                .http
                .put(format!("{}/sessions/{session}/artifacts/{name}", self.base))
                .bearer_auth(&self.token)
                .header("content-length", meta.len())
                .body(body)
                .send()
                .await
                .with_context(|| format!("uploading {name}"))?;
            Self::check(resp, &format!("uploading {name}")).await?;
            uploaded.push(name);
        }
        uploaded.sort();
        Ok(uploaded)
    }
}
