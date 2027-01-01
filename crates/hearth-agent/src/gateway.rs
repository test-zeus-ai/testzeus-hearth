//! Calls from the agent to the gateway. The agent always dials out; the gateway never needs a
//! route into the host except the advertised `agentUrl`.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::{StreamExt, TryStreamExt};
use hearth_core::upload::{Answer, Policy, Progress, Uploaded, upload};
use reqwest::{Body, Client, StatusCode};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

use crate::model::{Heartbeat, HeartbeatReply};

#[derive(Clone)]
pub struct Gateway {
    base: String,
    token: String,
    http: Client,
}

impl Gateway {
    pub fn new(base: &str, token: &str) -> Result<Self> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .context("building the HTTP client")?;
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
            http,
        })
    }

    pub async fn heartbeat(&self, hb: &Heartbeat) -> Result<HeartbeatReply, HeartbeatError> {
        let resp = self
            .http
            .post(format!("{}/internal/agent/heartbeat", self.base))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(10))
            .json(hb)
            .send()
            .await
            .map_err(|e| {
                HeartbeatError::Other(anyhow::Error::new(e).context("sending heartbeat"))
            })?;
        let status = resp.status();
        if status == StatusCode::UNAUTHORIZED {
            return Err(HeartbeatError::Revoked);
        }
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(HeartbeatError::Other(anyhow::anyhow!(
                "heartbeat: gateway answered {status}: {}",
                body.chars().take(300).collect::<String>()
            )));
        }
        // Older gateways answer `{"ok":true}` only; that is an unmanaged host.
        Ok(resp.json().await.unwrap_or_default())
    }

    /// Streams an uploaded app to `dest` and checks its SHA-256. The file only appears at
    /// `dest` once it is complete and verified.
    pub async fn download_app(&self, sha256: &str, dest: &Path) -> Result<()> {
        let resp = self
            .http
            .get(format!("{}/internal/agent/apps/{sha256}", self.base))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(900))
            .send()
            .await
            .context("requesting the app")?;
        check(resp.status(), "app download")?;
        let part = dest.with_extension("part");
        let mut file = tokio::fs::File::create(&part)
            .await
            .with_context(|| format!("creating {}", part.display()))?;
        let mut hasher = Sha256::new();
        let mut body = resp.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.context("reading the app download")?;
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        drop(file);
        let got = hex::encode(hasher.finalize());
        if got != sha256 {
            let _ = tokio::fs::remove_file(&part).await;
            bail!("app checksum mismatch: wanted {sha256}, got {got}");
        }
        tokio::fs::rename(&part, dest).await?;
        Ok(())
    }

    /// Streams a file to the session's artifacts, trying a few times. The error is one sentence for
    /// the session's user.
    pub async fn upload_artifact(
        &self,
        session: &str,
        name: &str,
        file: &Path,
    ) -> Result<Uploaded, String> {
        let len = match tokio::fs::metadata(file).await {
            Ok(meta) => meta.len(),
            Err(e) => {
                tracing::warn!(session, name, error = %e, "cannot read the file");
                return Err(format!("{name} was not saved: the file could not be read"));
            }
        };
        upload(Policy::default(), name, len, |progress| {
            self.send_file(session, name, file, len, progress)
        })
        .await
    }

    async fn send_file(
        &self,
        session: &str,
        name: &str,
        file: &Path,
        len: u64,
        progress: Progress,
    ) -> Result<Answer> {
        let f = tokio::fs::File::open(file)
            .await
            .with_context(|| format!("opening {}", file.display()))?;
        let body = ReaderStream::new(f).inspect_ok(move |chunk| progress.sent(chunk.len()));
        let resp = self
            .http
            .put(format!(
                "{}/internal/agent/sessions/{session}/artifacts/{name}",
                self.base
            ))
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_LENGTH, len)
            .header(reqwest::header::CONTENT_TYPE, content_type(name))
            .body(Body::wrap_stream(body))
            .send()
            .await?;
        Ok(Answer {
            status: resp.status().as_u16(),
            body: resp.text().await.unwrap_or_default(),
        })
    }

    /// Tells the farm that some of a session's files were lost. A gateway before 0.7.0 does not
    /// know this call and refuses it.
    pub async fn report_lost(&self, session: &str, error: &str) -> Result<()> {
        let resp = self
            .http
            .post(format!(
                "{}/internal/agent/sessions/{session}/artifact-error",
                self.base
            ))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(30))
            .json(&serde_json::json!({ "error": error }))
            .send()
            .await?;
        check(resp.status(), "reporting lost files")
    }
}

/// Why a heartbeat failed.
#[derive(Debug)]
pub enum HeartbeatError {
    /// The farm does not know this agent's token: the host was removed or reconnected elsewhere.
    Revoked,
    Other(anyhow::Error),
}

impl std::fmt::Display for HeartbeatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Revoked => write!(f, "the farm no longer accepts this agent's token"),
            Self::Other(e) => write!(f, "{e:#}"),
        }
    }
}

/// Trades a join code for the host name and token.
pub async fn join(base: &str, code: &str) -> Result<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Joined {
        host: String,
        token: String,
    }
    let resp = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()?
        .post(format!(
            "{}/internal/agent/join",
            base.trim_end_matches('/')
        ))
        .timeout(Duration::from_secs(20))
        .json(&serde_json::json!({ "code": code }))
        .send()
        .await
        .with_context(|| format!("cannot reach the farm at {base}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        let msg = body["error"]["message"].as_str().unwrap_or("no details");
        bail!("the farm refused the join code ({status}): {msg}");
    }
    let j: Joined = resp.json().await.context("reading the join answer")?;
    Ok((j.host, j.token))
}

fn check(status: StatusCode, what: &str) -> Result<()> {
    if status.is_success() {
        Ok(())
    } else {
        bail!("{what}: gateway answered {status}")
    }
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e) {
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("log" | "txt") => "text/plain; charset=utf-8",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn content_types() {
        assert_eq!(super::content_type("video.mp4"), "video/mp4");
        assert_eq!(
            super::content_type("device.log"),
            "text/plain; charset=utf-8"
        );
        assert_eq!(super::content_type("x"), "application/octet-stream");
    }
}
