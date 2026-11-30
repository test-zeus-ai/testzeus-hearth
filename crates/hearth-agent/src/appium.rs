//! One Appium server per device, plus the few W3C calls the agent makes itself (warm-up,
//! ending leftover sessions).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde_json::{Map, Value, json};
use tokio::process::Child;
use tokio::sync::Mutex;

use crate::process::{spawn_logged, wait_until};

pub struct Appium {
    bin: String,
    args: Vec<String>,
    pub port: u16,
    log: PathBuf,
    child: Mutex<Option<Child>>,
    http: Client,
}

impl Appium {
    pub fn new(bin: &str, args: &[String], port: u16, log_dir: &Path) -> Self {
        Self {
            bin: bin.to_string(),
            args: args.to_vec(),
            port,
            log: log_dir.join(format!("appium-{port}.log")),
            child: Mutex::new(None),
            http: Client::new(),
        }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Starts the server if it is not running and waits until it answers `/status`.
    pub async fn ensure_running(&self) -> Result<()> {
        let mut child = self.child.lock().await;
        let alive = match child.as_mut() {
            Some(c) => c.try_wait()?.is_none(),
            None => false,
        };
        if alive && self.status_ok().await {
            return Ok(());
        }
        if let Some(mut old) = child.take() {
            let _ = old.kill().await;
        }
        if self.status_ok().await {
            bail!("port {} is taken by another process", self.port);
        }
        let mut args = vec![
            "server".to_string(),
            "--address".into(),
            "127.0.0.1".into(),
            "--port".into(),
            self.port.to_string(),
            "--log-no-colors".into(),
            "--session-override".into(),
        ];
        args.extend(self.args.iter().cloned());
        *child = Some(spawn_logged(&self.bin, &args, &self.log)?);
        wait_until(
            "Appium to start",
            Duration::from_secs(60),
            Duration::from_millis(250),
            || self.status_ok(),
        )
        .await
        .with_context(|| format!("Appium did not start; see {}", self.log.display()))
    }

    async fn status_ok(&self) -> bool {
        let r = self
            .http
            .get(format!("{}/status", self.url()))
            .timeout(Duration::from_secs(2))
            .send()
            .await;
        r.is_ok_and(|r| r.status().is_success())
    }

    /// Ends every session the server still has (a client that went away without `DELETE`).
    pub async fn end_all_sessions(&self) -> Result<()> {
        let resp: Value = self
            .http
            .get(format!("{}/appium/sessions", self.url()))
            .timeout(Duration::from_secs(10))
            .send()
            .await?
            .json()
            .await?;
        let ids: Vec<String> = resp["value"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s["id"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        for id in ids {
            tracing::info!(port = self.port, session = %id, "ending a leftover Appium session");
            let _ = self.delete_session(&id).await;
        }
        Ok(())
    }

    /// Creates a session with `caps` and returns its id.
    pub async fn create_session(
        &self,
        caps: &Map<String, Value>,
        timeout: Duration,
    ) -> Result<String> {
        let body = json!({ "capabilities": { "alwaysMatch": caps, "firstMatch": [{}] } });
        let resp: Value = self
            .http
            .post(format!("{}/session", self.url()))
            .timeout(timeout)
            .json(&body)
            .send()
            .await
            .context("creating an Appium session")?
            .json()
            .await?;
        resp["value"]["sessionId"]
            .as_str()
            .map(str::to_string)
            .with_context(|| format!("Appium refused the session: {}", short(&resp)))
    }

    pub async fn delete_session(&self, id: &str) -> Result<()> {
        self.http
            .delete(format!("{}/session/{id}", self.url()))
            .timeout(Duration::from_secs(60))
            .send()
            .await?;
        Ok(())
    }

    /// A W3C command inside a session; returns `value`.
    pub async fn command(
        &self,
        id: &str,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value> {
        let mut req = self
            .http
            .request(method, format!("{}/session/{id}/{path}", self.url()))
            .timeout(Duration::from_secs(60));
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp: Value = req.send().await?.json().await?;
        if resp["value"]["error"].is_string() {
            bail!("{path}: {}", short(&resp));
        }
        Ok(resp["value"].clone())
    }

    pub async fn stop(&self) {
        if let Some(mut c) = self.child.lock().await.take() {
            let _ = c.kill().await;
        }
    }
}

fn short(v: &Value) -> String {
    let s = v["value"]["message"]
        .as_str()
        .map_or_else(|| v.to_string(), str::to_string);
    s.chars().take(400).collect()
}
