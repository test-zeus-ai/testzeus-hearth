//! A raw MCP client over an in-memory pipe, speaking newline-delimited JSON-RPC to the real
//! server, so tests check the protocol as clients see it.
#![allow(dead_code)]

pub mod farm;

use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};
use tokio::task::JoinHandle;

/// The newest protocol version that still has the `initialize` handshake.
pub const PROTOCOL: &str = "2025-11-25";

pub struct Client {
    writer: WriteHalf<DuplexStream>,
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    next_id: u64,
    pub server: JoinHandle<anyhow::Result<()>>,
}

impl Client {
    /// Starts the server for `url` and `key` on an in-memory pipe. No handshake yet.
    pub fn connect(url: &str, key: &str) -> Self {
        Self::with_config(hearth_mcp::Config {
            url: url.into(),
            key: key.into(),
            missing_key: None,
        })
    }

    /// Starts the server with no key, as `hearth mcp` does when none is set. No handshake yet.
    pub fn connect_without_key(url: &str, why: &str) -> Self {
        Self::with_config(hearth_mcp::Config::without_key(url, why).expect("config"))
    }

    fn with_config(config: hearth_mcp::Config) -> Self {
        let (ours, theirs) = tokio::io::duplex(8 << 20);
        let (server_read, server_write) = tokio::io::split(theirs);
        let server = tokio::spawn(hearth_mcp::serve(config, server_read, server_write));
        let (read, writer) = tokio::io::split(ours);
        Self {
            writer,
            lines: BufReader::new(read).lines(),
            next_id: 1,
            server,
        }
    }

    /// Starts the server and completes `initialize` + `notifications/initialized`.
    pub async fn ready(url: &str, key: &str) -> (Self, Value) {
        let mut c = Self::connect(url, key);
        let init = c.initialize().await;
        (c, init)
    }

    pub async fn initialize(&mut self) -> Value {
        let params = json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "test-client", "version": "0.0.0"}
        });
        let answer = self.request("initialize", params).await;
        self.notify("notifications/initialized").await;
        answer
    }

    pub async fn send(&mut self, message: &Value) {
        let mut line = serde_json::to_vec(message).expect("json");
        line.push(b'\n');
        self.writer.write_all(&line).await.expect("write");
        self.writer.flush().await.expect("flush");
    }

    pub async fn notify(&mut self, method: &str) {
        self.send(&json!({"jsonrpc": "2.0", "method": method}))
            .await;
    }

    /// Sends a request and answers the whole JSON-RPC response (with `result` or `error`).
    pub async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        self.response(id).await
    }

    async fn response(&mut self, id: u64) -> Value {
        let read = async {
            loop {
                let line = self
                    .lines
                    .next_line()
                    .await
                    .expect("read")
                    .expect("server closed");
                let msg: Value = serde_json::from_str(&line).expect("server sent bad JSON");
                if msg["id"] == json!(id) {
                    return msg;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(60), read)
            .await
            .expect("no response in time")
    }

    /// `tools/call`; answers the `result`.
    pub async fn call(&mut self, name: &str, arguments: Value) -> Value {
        let answer = self
            .request("tools/call", json!({"name": name, "arguments": arguments}))
            .await;
        assert!(
            answer.get("error").is_none(),
            "protocol error for {name}: {answer}"
        );
        answer["result"].clone()
    }

    /// Closes the client's side and waits for the server to finish.
    pub async fn shutdown(self) -> anyhow::Result<()> {
        drop(self.writer);
        drop(self.lines);
        tokio::time::timeout(Duration::from_secs(10), self.server).await??
    }
}

/// The text of a tool result's first text block.
pub fn text_of(result: &Value) -> String {
    result["content"]
        .as_array()
        .and_then(|blocks| blocks.iter().find(|b| b["type"] == "text"))
        .and_then(|b| b["text"].as_str())
        .unwrap_or_default()
        .to_owned()
}

/// The first text block parsed as JSON.
pub fn json_of(result: &Value) -> Value {
    serde_json::from_str(&text_of(result)).expect("tool text is JSON")
}

/// The first image block: (data, mimeType).
pub fn image_of(result: &Value) -> Option<(String, String)> {
    result["content"]
        .as_array()?
        .iter()
        .find(|b| b["type"] == "image")
        .map(|b| {
            (
                b["data"].as_str().unwrap_or_default().to_owned(),
                b["mimeType"].as_str().unwrap_or_default().to_owned(),
            )
        })
}

pub fn is_error(result: &Value) -> bool {
    result["isError"] == json!(true)
}
