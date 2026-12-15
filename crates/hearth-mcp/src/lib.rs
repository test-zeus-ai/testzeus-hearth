//! hearth-mcp: a Model Context Protocol server that lets coding agents use a Hearth farm.
//!
//! Agents check the farm, open a real browser or device on it, drive it, look at screenshots,
//! and find sessions and their recordings. The server speaks MCP over stdio; `hearth mcp` runs
//! it with [`serve_stdio`].
//!
//! Nothing is written to stdout except protocol messages, and the API key is never logged or
//! returned to the agent.

mod client;
mod output;
mod params;
mod server;
mod sessions;
mod shape;
mod snippets;
mod tools;
mod webdriver;

use std::fmt;

use anyhow::{Context, bail};
use rmcp::ServiceExt;
use tokio::io::{AsyncRead, AsyncWrite};

pub use server::HearthServer;

/// The farm to use and the key to use it with.
#[derive(Clone)]
pub struct Config {
    /// The farm URL, for example `http://localhost:8080`, without a trailing slash.
    pub url: String,
    /// The team's API key. Empty when [`Config::missing_key`] is set.
    pub key: String,
    /// Set when there is no key: the server still starts and lists its tools, and every tool
    /// call answers with this message, which tells the user how to add one.
    pub missing_key: Option<String>,
}

impl Config {
    /// Checks and normalises the URL (http or https, no trailing slash) and the key.
    pub fn new(url: &str, key: &str) -> anyhow::Result<Self> {
        let key = key.trim();
        if key.is_empty() {
            bail!("HEARTH_KEY is empty");
        }
        Ok(Self {
            url: checked_url(url)?,
            key: key.to_owned(),
            missing_key: None,
        })
    }

    /// A config with a farm URL but no key, so MCP clients and directories can start the server
    /// and list its tools. `why` is what every tool call answers: say how to add a key.
    pub fn without_key(url: &str, why: &str) -> anyhow::Result<Self> {
        Ok(Self {
            url: checked_url(url)?,
            key: String::new(),
            missing_key: Some(why.trim().to_owned()),
        })
    }

    /// Checks the config again, as [`Config::new`] or [`Config::without_key`] would.
    fn checked(&self) -> anyhow::Result<Self> {
        match &self.missing_key {
            Some(why) => Self::without_key(&self.url, why),
            None => Self::new(&self.url, &self.key),
        }
    }
}

/// Checks and normalises a farm URL: http or https, no credentials, no trailing slash.
fn checked_url(url: &str) -> anyhow::Result<String> {
    let parsed = url::Url::parse(url.trim()).context("HEARTH_URL is not a URL")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("HEARTH_URL must start with http:// or https://");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("put the key in HEARTH_KEY, not in HEARTH_URL");
    }
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("url", &self.url)
            .field("key", &"<redacted>")
            .finish()
    }
}

/// Serves MCP on stdin and stdout until the client disconnects, then ends the browser and
/// device sessions the agent left open.
pub async fn serve_stdio(config: Config) -> anyhow::Result<()> {
    serve(config, tokio::io::stdin(), tokio::io::stdout()).await
}

/// Serves MCP on any byte stream pair (newline-delimited JSON-RPC), as [`serve_stdio`] does.
pub async fn serve<R, W>(config: Config, reader: R, writer: W) -> anyhow::Result<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let config = config.checked()?;
    let server = HearthServer::new(&config)?;
    let running = server
        .clone()
        .serve((reader, writer))
        .await
        .context("the MCP client did not complete the handshake")?;
    let outcome = running.waiting().await;
    server.close_open_sessions().await;
    outcome.context("the MCP connection failed")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_normalises_the_url() {
        let c = Config::new(" http://localhost:8080/ ", " hth_k ").expect("config");
        assert_eq!(c.url, "http://localhost:8080");
        assert_eq!(c.key, "hth_k");
        let c = Config::new("https://farm.test/base/", "k").expect("config");
        assert_eq!(c.url, "https://farm.test/base");
    }

    #[test]
    fn config_refuses_bad_input() {
        assert!(Config::new("farm.test", "k").is_err());
        assert!(Config::new("ftp://farm.test", "k").is_err());
        assert!(Config::new("http://u:k@farm.test", "k").is_err());
        assert!(Config::new("http://farm.test", " ").is_err());
    }

    #[test]
    fn config_without_a_key_keeps_the_reason() {
        let c = Config::without_key("http://farm.test/", " set HEARTH_KEY ").expect("config");
        assert_eq!(c.url, "http://farm.test");
        assert!(c.key.is_empty());
        assert_eq!(c.missing_key.as_deref(), Some("set HEARTH_KEY"));
        assert!(c.checked().is_ok());
        assert!(Config::without_key("farm.test", "x").is_err());
    }

    #[test]
    fn every_tool_is_listed_without_a_key() {
        let c = Config::without_key("http://farm.test", "no key").expect("config");
        let names = HearthServer::new(&c).expect("server").tool_names();
        assert_eq!(names.len(), 28, "{names:?}");
    }

    #[test]
    fn debug_hides_the_key() {
        let c = Config::new("http://farm.test", "hth_secret").expect("config");
        assert!(!format!("{c:?}").contains("hth_secret"));
    }

    #[test]
    fn every_tool_is_routed() {
        let c = Config::new("http://farm.test", "k").expect("config");
        let names = HearthServer::new(&c).expect("server").tool_names();
        for want in [
            "farm_status",
            "list_sessions",
            "get_session",
            "stop_session",
            "session_screenshot",
            "connection_info",
            "upload_app",
            "browser_open",
            "browser_navigate",
            "browser_click",
            "browser_type",
            "browser_text",
            "browser_screenshot",
            "browser_eval",
            "browser_close",
            "device_open",
            "device_tap",
            "device_type",
            "device_screenshot",
            "device_source",
            "device_close",
            "hosts_list",
            "host_show",
            "host_add",
            "host_set_plan",
            "host_drain",
            "host_resume",
            "host_remove",
        ] {
            assert!(names.iter().any(|n| n == want), "missing {want}");
        }
        assert_eq!(names.len(), 28);
    }
}
