//! Running the platform tools (`adb`, `xcrun`, `ffmpeg`...) with timeouts and readable errors.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::process::{Child, Command};

/// Runs a command to completion and returns its stdout. Fails on a non-zero exit, with stderr
/// in the error.
pub async fn run<I, S>(program: impl AsRef<OsStr>, args: I, timeout: Duration) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let program = program.as_ref();
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let line = describe(&cmd);
    let child = cmd.spawn().with_context(|| format!("cannot run {line}"))?;
    let out = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .with_context(|| format!("{line} took longer than {timeout:?}"))?
        .with_context(|| format!("running {line}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        bail!(
            "{line} failed ({}): {}",
            out.status,
            tail(if err.trim().is_empty() { &stdout } else { &err })
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Starts a long-running process whose output goes to `log`.
pub fn spawn_logged<I, S>(program: impl AsRef<OsStr>, args: I, log: &Path) -> Result<Child>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let file = std::fs::File::create(log).with_context(|| format!("creating {}", log.display()))?;
    let mut cmd = Command::new(program.as_ref());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file)
        .kill_on_drop(true);
    let line = describe(&cmd);
    cmd.spawn().with_context(|| format!("cannot start {line}"))
}

/// Asks a child to stop with SIGINT (so recorders finish their file), then waits. Kills it
/// if it does not exit in time.
pub async fn interrupt(child: &mut Child, grace: Duration) -> Result<()> {
    if let Some(pid) = child.id() {
        let _ = Command::new("kill")
            .args(["-INT", &pid.to_string()])
            .status()
            .await;
    }
    match tokio::time::timeout(grace, child.wait()).await {
        Ok(status) => {
            status?;
        }
        Err(_) => {
            let _ = child.kill().await;
        }
    }
    Ok(())
}

/// Polls `check` until it returns true or `timeout` passes.
pub async fn wait_until<F, Fut>(
    what: &str,
    timeout: Duration,
    every: Duration,
    mut check: F,
) -> Result<()>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if check().await {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            bail!("timed out after {timeout:?} waiting for {what}");
        }
        tokio::time::sleep(every).await;
    }
}

fn describe(cmd: &Command) -> String {
    let std = cmd.as_std();
    let mut s = std.get_program().to_string_lossy().into_owned();
    for a in std.get_args().take(4) {
        s.push(' ');
        s.push_str(&a.to_string_lossy());
    }
    format!("`{s}`")
}

fn tail(s: &str) -> String {
    let t = s.trim();
    let start = t.len().saturating_sub(600);
    let start = (start..t.len())
        .find(|&i| t.is_char_boundary(i))
        .unwrap_or(t.len());
    t[start..].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn run_returns_stdout_and_reports_failures() {
        let out = run("sh", ["-c", "echo hi"], Duration::from_secs(5))
            .await
            .expect("ok");
        assert_eq!(out.trim(), "hi");
        let err = run(
            "sh",
            ["-c", "echo boom >&2; exit 3"],
            Duration::from_secs(5),
        )
        .await
        .expect_err("fails");
        assert!(format!("{err:#}").contains("boom"));
        let err = run("sh", ["-c", "sleep 5"], Duration::from_millis(100))
            .await
            .expect_err("times out");
        assert!(format!("{err:#}").contains("longer"));
    }

    #[tokio::test]
    async fn wait_until_times_out() {
        let r = wait_until(
            "never",
            Duration::from_millis(50),
            Duration::from_millis(10),
            || async { false },
        )
        .await;
        assert!(r.is_err());
        let r = wait_until(
            "now",
            Duration::from_millis(50),
            Duration::from_millis(10),
            || async { true },
        )
        .await;
        assert!(r.is_ok());
    }

    #[test]
    fn tail_keeps_the_end() {
        let long = "x".repeat(1000) + "END";
        assert!(tail(&long).ends_with("END"));
        assert!(tail(&long).len() <= 600);
    }
}
