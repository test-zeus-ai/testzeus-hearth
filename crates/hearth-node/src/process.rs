//! The browsers and drivers the node starts: what they said last, and how they ended.

use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Result, bail};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;
use tokio_util::sync::CancellationToken;

/// How much of a program's output is kept.
const TAIL: usize = 16 * 1024;
/// The longest line worth showing to a user.
const MAX_LINE: usize = 300;

/// The end of a program's output. Always read, so the program never waits for a reader.
#[derive(Clone, Default)]
pub struct Output {
    tail: Arc<Mutex<Vec<u8>>>,
    closed: CancellationToken,
}

impl Output {
    pub fn follow(mut from: impl AsyncRead + Unpin + Send + 'static) -> Self {
        let output = Self::default();
        let this = output.clone();
        tokio::spawn(async move {
            let mut chunk = [0; 4096];
            while let Ok(n @ 1..) = from.read(&mut chunk).await {
                let mut tail = this.tail.lock().unwrap_or_else(PoisonError::into_inner);
                tail.extend_from_slice(&chunk[..n]);
                let extra = tail.len().saturating_sub(TAIL);
                tail.drain(..extra);
            }
            this.closed.cancel();
        });
        output
    }

    /// What the program said last, once it has ended.
    async fn text(&self) -> String {
        // A child process can keep the output open, so do not wait for long.
        let _ = tokio::time::timeout(Duration::from_millis(500), self.closed.cancelled()).await;
        let tail = self.tail.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&tail).into_owned()
    }
}

/// A browser the node started itself.
pub struct Browser {
    pub child: Child,
    pub output: Output,
}

/// A browser that is gone.
pub struct Ended {
    pub status: ExitStatus,
    output: Output,
}

impl Browser {
    /// How the browser ended, or nothing while it runs.
    pub fn ended(&mut self) -> Option<Ended> {
        let status = self.child.try_wait().ok().flatten()?;
        Some(Ended {
            status,
            output: self.output.clone(),
        })
    }
}

impl Ended {
    /// `what (signal 5): reason`, for a browser that ended before it was ready.
    pub async fn while_starting(&self, what: &str) -> String {
        let text = self.output.text().await;
        describe(what, self.status, fatal(&text).or_else(|| error(&text)))
    }

    /// The same for a browser that ended during a session. Healthy browsers print errors too, so
    /// only a fatal one is given as the reason.
    pub async fn while_serving(&self, what: &str) -> String {
        describe(what, self.status, fatal(&self.output.text().await))
    }
}

/// Waits until the server `what` listens on `port`, or has ended; then `log` says why.
pub async fn wait_for_port(server: &mut Child, port: u16, what: &str, log: &Path) -> Result<()> {
    for _ in 0..300 {
        if let Some(status) = server.try_wait()? {
            let what = format!("{what} did not start");
            bail!(ended_while_starting(&what, status, log).await);
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!("{what} did not start on port {port}")
}

/// Describes a server that ended before it was ready, from its log.
async fn ended_while_starting(what: &str, status: ExitStatus, log: &Path) -> String {
    let text = tokio::fs::read(log).await.unwrap_or_default();
    let text = String::from_utf8_lossy(&text[text.len().saturating_sub(TAIL)..]).into_owned();
    let last = || text.lines().rev().find(|l| !l.trim().is_empty());
    let reason = fatal(&text)
        .or_else(|| error(&text))
        .or_else(|| last().map(shown));
    describe(what, status, reason)
}

fn describe(what: &str, status: ExitStatus, reason: Option<String>) -> String {
    let how = match (status.signal(), status.code()) {
        (Some(signal), _) => format!("signal {signal}"),
        (None, Some(code)) => format!("exit code {code}"),
        (None, None) => "unknown exit".into(),
    };
    match reason {
        Some(reason) => format!("{what} ({how}): {reason}"),
        None => format!("{what} ({how})"),
    }
}

/// The last line Chromium logged as fatal: `[pid:tid:date/time:FATAL:file.cc(1)] message`.
fn fatal(text: &str) -> Option<String> {
    let mut lines = text.lines().rev();
    lines
        .find(|l| l.starts_with('[') && l.contains(":FATAL:"))
        .map(shown)
}

/// The last line that speaks of an error, whoever wrote it.
fn error(text: &str) -> Option<String> {
    let mut lines = text.lines().rev();
    lines
        .find(|l| l.to_ascii_lowercase().contains("error"))
        .map(shown)
}

/// A line as a user should see it: without Chromium's prefix and control characters, and short.
fn shown(line: &str) -> String {
    let message = match line.split_once("] ") {
        Some((prefix, message)) if prefix.starts_with('[') => message,
        _ => line,
    };
    message
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_LINE)
        .collect()
}

#[cfg(test)]
mod tests {
    use tokio::process::Command;

    use super::*;

    const X11: &str = "\
[7:7:0101/10.1:ERROR:bus.cc(407)] Failed to connect to the bus
[7:7:0101/10.1:FATAL:env.cc(257)] The platform failed to initialize.
#0 0x5581 base::debug::CollectStackTrace()
[end of stack trace]
";

    #[test]
    fn the_fatal_line_wins() {
        let found = fatal(X11).unwrap();
        assert_eq!(found, "The platform failed to initialize.");
        assert_eq!(error(X11).unwrap(), "Failed to connect to the bus");
        assert_eq!(fatal("FATAL: of the page\n"), None);
    }

    #[test]
    fn lines_are_short_and_printable() {
        assert_eq!(
            shown("\u{1b}[31mError: no\u{7} port  "),
            "[31mError: no port"
        );
        assert_eq!(shown(&"e".repeat(9000)).len(), MAX_LINE);
    }

    #[test]
    fn endings_are_named() {
        let of = |raw| describe("it ended", ExitStatus::from_raw(raw), None);
        assert_eq!(of(11), "it ended (signal 11)");
        assert_eq!(of(3 << 8), "it ended (exit code 3)");
    }

    #[tokio::test]
    async fn only_the_end_of_the_output_is_kept() {
        let text = format!("{}last\n", "x".repeat(3 * TAIL));
        let output = Output::follow(std::io::Cursor::new(text.into_bytes()));
        let kept = output.text().await;
        assert_eq!(kept.len(), TAIL);
        assert!(kept.ends_with("last\n"));
    }

    async fn server_that(does: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("server.log");
        let file = std::fs::File::create(&log).unwrap();
        let mut server = Command::new("sh")
            .args(["-c", does])
            .stdout(file.try_clone().unwrap())
            .stderr(file)
            .spawn()
            .unwrap();
        // Nothing listens on port 1.
        let waited = wait_for_port(&mut server, 1, "the WebDriver", &log);
        let waited = tokio::time::timeout(Duration::from_secs(5), waited).await;
        waited.expect("noticed at once").unwrap_err().to_string()
    }

    #[tokio::test]
    async fn a_server_that_ends_while_starting_says_why() {
        assert_eq!(
            server_that("echo 'bind() failed: Address already in use (98)'; exit 1").await,
            "the WebDriver did not start (exit code 1): bind() failed: Address already in use (98)"
        );
        assert_eq!(
            server_that("echo \"Error: Cannot find module 'x'\"; echo '    at node:1'; exit 1")
                .await,
            "the WebDriver did not start (exit code 1): Error: Cannot find module 'x'"
        );
        assert_eq!(
            server_that("exit 7").await,
            "the WebDriver did not start (exit code 7)"
        );
    }
}
