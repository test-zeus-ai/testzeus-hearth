//! HTTP calls to the farm's gateway: the JSON API and the W3C WebDriver endpoint.
//!
//! The key travels only in the `Authorization` header; it never appears in a URL, a log line or
//! an error message.

use std::path::Path;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderValue};
use reqwest::{Method, RequestBuilder, Response};
use serde_json::{Value, json};
use tokio_util::io::ReaderStream;

use crate::Config;

/// Plain API calls and WebDriver commands.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(90);
/// A new session may wait in the farm's queue (up to 5 minutes for devices) and then boot.
pub const NEW_SESSION_TIMEOUT: Duration = Duration::from_secs(600);
/// Uploads of large apps over a slow link.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(1800);

/// Why a call to the farm failed. The message is what the agent reads.
#[derive(Debug, thiserror::Error)]
pub enum FarmError {
    /// The farm answered with an error: `{"error": {"code", "message"}}` or W3C `value`.
    #[error("{message} (HTTP {status}, {code})")]
    Farm {
        status: u16,
        code: String,
        message: String,
    },
    /// The farm could not be reached, or the connection broke.
    #[error("cannot reach the farm: {0}")]
    Transport(String),
    /// Bad input, or an answer this client does not understand.
    #[error("{0}")]
    Invalid(String),
}

impl From<reqwest::Error> for FarmError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            return FarmError::Transport("the farm did not answer in time".into());
        }
        FarmError::Transport(e.without_url().to_string())
    }
}

pub type FarmResult<T> = Result<T, FarmError>;

/// Turns an error answer into a [`FarmError`], reading both of the farm's error shapes.
pub fn farm_error(status: u16, body: &[u8]) -> FarmError {
    let parsed: Option<Value> = serde_json::from_slice(body).ok();
    let field = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    if let Some(v) = &parsed {
        if let Some(e) = v.get("error").filter(|e| e.is_object()) {
            return FarmError::Farm {
                status,
                code: field(e, "code").unwrap_or_else(|| "error".into()),
                message: field(e, "message").unwrap_or_default(),
            };
        }
        if let Some(w) = v.get("value").filter(|w| w.get("error").is_some()) {
            return FarmError::Farm {
                status,
                code: field(w, "error").unwrap_or_else(|| "error".into()),
                message: field(w, "message").unwrap_or_default(),
            };
        }
    }
    let text = String::from_utf8_lossy(body)
        .trim()
        .chars()
        .take(500)
        .collect();
    FarmError::Farm {
        status,
        code: "http_error".into(),
        message: text,
    }
}

/// A connection to one farm with one key.
#[derive(Clone)]
pub struct FarmClient {
    base: String,
    auth: HeaderValue,
    http: reqwest::Client,
    /// Why there is no key, when there is none: every call answers this instead of sending.
    missing_key: Option<String>,
}

impl FarmClient {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        let mut auth = match config.missing_key {
            // Never sent: `ready` stops every call first.
            Some(_) => HeaderValue::from_static("Bearer"),
            None => HeaderValue::from_str(&format!("Bearer {}", config.key))
                .map_err(|_| anyhow::anyhow!("the API key has characters a header cannot carry"))?,
        };
        auth.set_sensitive(true);
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("hearth-mcp/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            base: config.url.clone(),
            auth,
            http,
            missing_key: config.missing_key.clone(),
        })
    }

    /// Fails with the setup message when the server started without a key.
    fn ready(&self) -> FarmResult<()> {
        match &self.missing_key {
            Some(why) => Err(FarmError::Invalid(why.clone())),
            None => Ok(()),
        }
    }

    /// The farm URL, without a trailing slash.
    pub fn base(&self) -> &str {
        &self.base
    }

    fn request(&self, method: Method, path: &str, timeout: Duration) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header(AUTHORIZATION, self.auth.clone())
            .timeout(timeout)
    }

    /// Sends the request and returns the response if it succeeded.
    async fn send(req: RequestBuilder) -> FarmResult<Response> {
        let resp = req.send().await?;
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status().as_u16();
        let body = resp.bytes().await.unwrap_or_default();
        Err(farm_error(status, &body))
    }

    async fn json_body(resp: Response) -> FarmResult<Value> {
        let bytes = resp.bytes().await?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes)
            .map_err(|e| FarmError::Invalid(format!("the farm answered with bad JSON: {e}")))
    }

    /// `GET` a JSON API route.
    pub async fn get_json(&self, path: &str) -> FarmResult<Value> {
        self.ready()?;
        let resp = Self::send(self.request(Method::GET, path, DEFAULT_TIMEOUT)).await?;
        Self::json_body(resp).await
    }

    /// `POST` or `PUT` a JSON body to an API route; an empty answer is `null`.
    pub async fn send_json(&self, method: Method, path: &str, body: &Value) -> FarmResult<Value> {
        self.ready()?;
        let req = self.request(method, path, DEFAULT_TIMEOUT).json(body);
        Self::json_body(Self::send(req).await?).await
    }

    /// `DELETE` a JSON API route; an empty answer is `null`.
    pub async fn delete(&self, path: &str) -> FarmResult<Value> {
        self.ready()?;
        let resp = Self::send(self.request(Method::DELETE, path, DEFAULT_TIMEOUT)).await?;
        Self::json_body(resp).await
    }

    /// `GET` a binary route; answers the bytes and the content type.
    pub async fn get_bytes(&self, path: &str) -> FarmResult<(Vec<u8>, String)> {
        self.ready()?;
        let resp = Self::send(self.request(Method::GET, path, DEFAULT_TIMEOUT)).await?;
        let kind = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        Ok((resp.bytes().await?.to_vec(), kind))
    }

    /// Streams a local file to `POST /api/apps`.
    pub async fn upload_app(&self, path: &Path, name: &str) -> FarmResult<Value> {
        self.ready()?;
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|e| FarmError::Invalid(format!("cannot open {}: {e}", path.display())))?;
        let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
        let body = reqwest::Body::wrap_stream(ReaderStream::new(file));
        let req = self
            .request(Method::POST, "/api/apps", UPLOAD_TIMEOUT)
            .header("x-filename", name)
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(CONTENT_LENGTH, size)
            .body(body);
        Self::json_body(Self::send(req).await?).await
    }

    /// One W3C WebDriver command under `/wd/hub`; answers the `value` field.
    pub async fn webdriver(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        timeout: Duration,
    ) -> FarmResult<Value> {
        self.ready()?;
        let mut req = self.request(method.clone(), &format!("/wd/hub{path}"), timeout);
        if method == Method::POST {
            req = req.json(&body.unwrap_or_else(|| json!({})));
        }
        let resp = Self::send(req).await?;
        let mut answer = Self::json_body(resp).await?;
        Ok(answer
            .get_mut("value")
            .map(Value::take)
            .unwrap_or(Value::Null))
    }

    /// [`Self::webdriver`] with the default timeout.
    pub async fn wd(&self, method: Method, path: &str, body: Option<Value>) -> FarmResult<Value> {
        self.webdriver(method, path, body, DEFAULT_TIMEOUT).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_json_api_errors() {
        let e = farm_error(
            409,
            br#"{"error":{"code":"not_running","message":"it ended"}}"#,
        );
        assert_eq!(e.to_string(), "it ended (HTTP 409, not_running)");
    }

    #[test]
    fn reads_w3c_errors() {
        let body =
            br#"{"value":{"error":"no such element","message":"nothing matches","stacktrace":""}}"#;
        let e = farm_error(404, body);
        assert_eq!(e.to_string(), "nothing matches (HTTP 404, no such element)");
    }

    #[test]
    fn falls_back_to_the_body_text() {
        let e = farm_error(502, b"bad gateway\n");
        assert_eq!(e.to_string(), "bad gateway (HTTP 502, http_error)");
    }

    #[test]
    fn the_key_is_not_in_debug_output() {
        let config = Config::new("http://farm.test", "hth_secret").expect("config");
        let client = FarmClient::new(&config).expect("client");
        assert!(!format!("{:?}", client.auth).contains("hth_secret"));
    }
}
