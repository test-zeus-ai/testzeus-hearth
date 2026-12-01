//! A transparent WebSocket proxy. It forwards the client's upgrade request to the upstream, hands
//! the upstream's `101` back to the client, and then copies bytes both ways. Frames are never
//! parsed, so Playwright, CDP and anything else over WebSocket pass through unchanged.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(60);

/// Headers of the client's handshake that the upstream needs.
const HANDSHAKE_HEADERS: [HeaderName; 4] = [
    header::SEC_WEBSOCKET_KEY,
    header::SEC_WEBSOCKET_VERSION,
    header::SEC_WEBSOCKET_PROTOCOL,
    header::SEC_WEBSOCKET_EXTENSIONS,
];

/// Headers of the upstream's `101` that go back to the client.
const ACCEPT_HEADERS: [HeaderName; 3] = [
    header::SEC_WEBSOCKET_ACCEPT,
    header::SEC_WEBSOCKET_PROTOCOL,
    header::SEC_WEBSOCKET_EXTENSIONS,
];

/// Bytes moved in each direction when the splice ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpliceEnd {
    pub client_to_upstream: u64,
    pub upstream_to_client: u64,
    pub error: bool,
}

/// The result of a successful upstream handshake.
pub struct Spliced {
    /// The `101` to send to the client.
    pub response: Response<Full<Bytes>>,
    /// Resolves when either side closes.
    pub done: oneshot::Receiver<SpliceEnd>,
    /// Cuts the connection, e.g. when a session runs out of time.
    pub abort: AbortHandle,
}

/// Why the upstream refused the handshake; its status and body go back to the client as-is.
#[derive(Debug)]
pub struct Refused {
    pub status: StatusCode,
    pub body: Bytes,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "upstream answered {}", self.status)
    }
}
impl std::error::Error for Refused {}

/// True if the request asks to upgrade to WebSocket.
pub fn is_websocket_upgrade(headers: &HeaderMap) -> bool {
    let has = |name: HeaderName, needle: &str| {
        headers
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|v| v.split(',').any(|p| p.trim().eq_ignore_ascii_case(needle)))
    };
    has(header::CONNECTION, "upgrade") && has(header::UPGRADE, "websocket")
}

/// Proxies a WebSocket handshake to `upstream` (`host:port`) at `path_and_query`.
///
/// `client_upgrade` comes from the incoming request's extensions. `forward` are extra headers to
/// send upstream (the WebSocket handshake headers are copied from `client_headers`).
pub async fn splice_websocket(
    client_upgrade: OnUpgrade,
    client_headers: &HeaderMap,
    upstream: &str,
    path_and_query: &str,
    forward: HeaderMap,
) -> Result<Spliced> {
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(upstream))
        .await
        .with_context(|| format!("timed out connecting to {upstream}"))?
        .with_context(|| format!("cannot connect to {upstream}"))?;
    tcp.set_nodelay(true).ok();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
        .await
        .context("upstream HTTP handshake failed")?;
    tokio::spawn(async move {
        if let Err(e) = conn.with_upgrades().await {
            tracing::debug!(error = %e, "upstream connection ended");
        }
    });

    let mut req = Request::get(path_and_query)
        .header(header::HOST, upstream)
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket")
        .body(Full::<Bytes>::default())?;
    for name in HANDSHAKE_HEADERS {
        if let Some(v) = client_headers.get(&name) {
            req.headers_mut().insert(name, v.clone());
        }
    }
    for (name, value) in forward.iter() {
        req.headers_mut().insert(name, value.clone());
    }

    let mut resp = tokio::time::timeout(HANDSHAKE_TIMEOUT, sender.send_request(req))
        .await
        .context("timed out waiting for the upstream handshake")?
        .context("upstream handshake failed")?;
    if resp.status() != StatusCode::SWITCHING_PROTOCOLS {
        let status = resp.status();
        let body = resp
            .into_body()
            .collect()
            .await
            .map(|b| b.to_bytes())
            .unwrap_or_default();
        return Err(Refused { status, body }.into());
    }

    let mut client_resp = Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket")
        .body(Full::<Bytes>::default())?;
    for name in ACCEPT_HEADERS {
        if let Some(v) = resp.headers().get(&name) {
            client_resp.headers_mut().insert(name, v.clone());
        }
    }
    if !client_resp
        .headers()
        .contains_key(header::SEC_WEBSOCKET_ACCEPT)
    {
        bail!("upstream switched protocols without Sec-WebSocket-Accept");
    }

    let upstream_upgrade = hyper::upgrade::on(&mut resp);
    let (tx, rx) = oneshot::channel();
    let task = tokio::spawn(async move {
        let end = match tokio::try_join!(client_upgrade, upstream_upgrade) {
            Ok((client, upstream)) => {
                let mut client = TokioIo::new(client);
                let mut upstream = TokioIo::new(upstream);
                match tokio::io::copy_bidirectional(&mut client, &mut upstream).await {
                    Ok((up, down)) => SpliceEnd {
                        client_to_upstream: up,
                        upstream_to_client: down,
                        error: false,
                    },
                    Err(e) => {
                        tracing::debug!(error = %e, "websocket splice ended with an error");
                        SpliceEnd {
                            error: true,
                            ..Default::default()
                        }
                    }
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "websocket upgrade failed");
                SpliceEnd {
                    error: true,
                    ..Default::default()
                }
            }
        };
        let _ = tx.send(end);
    });
    Ok(Spliced {
        response: client_resp,
        done: rx,
        abort: task.abort_handle(),
    })
}

/// Copies the headers named in `names` (case-insensitive prefixes ending in `*` allowed).
pub fn pick_headers(from: &HeaderMap, names: &[&str]) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (name, value) in from.iter() {
        let n = name.as_str();
        let wanted = names.iter().any(|w| match w.strip_suffix('*') {
            Some(prefix) => n.starts_with(prefix),
            None => n == *w,
        });
        if wanted {
            out.append(name.clone(), value.clone());
        }
    }
    out
}

pub fn header_value(s: &str) -> Result<HeaderValue> {
    HeaderValue::from_str(s).context("value is not a valid header")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_websocket_upgrade_in_token_lists() {
        let mut h = HeaderMap::new();
        h.insert(
            header::CONNECTION,
            HeaderValue::from_static("keep-alive, Upgrade"),
        );
        h.insert(header::UPGRADE, HeaderValue::from_static("WebSocket"));
        assert!(is_websocket_upgrade(&h));
        h.insert(header::UPGRADE, HeaderValue::from_static("h2c"));
        assert!(!is_websocket_upgrade(&h));
    }

    #[test]
    fn picks_exact_and_prefixed_headers() {
        let mut h = HeaderMap::new();
        h.insert("user-agent", HeaderValue::from_static("Playwright/1.65.1"));
        h.insert("x-playwright-browser", HeaderValue::from_static("chromium"));
        h.insert("authorization", HeaderValue::from_static("Bearer x"));
        let picked = pick_headers(&h, &["user-agent", "x-playwright-*"]);
        assert_eq!(picked.len(), 2);
        assert!(!picked.contains_key("authorization"));
    }
}
