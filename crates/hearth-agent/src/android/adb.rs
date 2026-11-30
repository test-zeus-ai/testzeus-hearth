//! `adb` calls for one emulator.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::StreamExt;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::device::Frames;
use crate::process::{interrupt, run, wait_until};

/// Where the session video is written on the device.
const REMOTE_VIDEO: &str = "/data/local/tmp/hearth-session.mp4";

#[derive(Debug, Clone)]
pub struct Adb {
    pub bin: PathBuf,
    pub serial: String,
}

/// A running on-device recording.
pub struct Recording {
    /// The local `adb shell` that runs `screenrecord`.
    child: Child,
    /// `screenrecord`'s pid on the device.
    remote_pid: String,
    /// Where the video ends up on this host.
    local: PathBuf,
}

impl Adb {
    pub async fn cmd(&self, args: &[&str], timeout: Duration) -> Result<String> {
        let mut all = vec!["-s", self.serial.as_str()];
        all.extend_from_slice(args);
        run(&self.bin, all, timeout).await
    }

    pub async fn shell(&self, script: &str) -> Result<String> {
        self.cmd(&["shell", script], Duration::from_secs(60)).await
    }

    pub async fn getprop(&self, name: &str) -> Result<String> {
        Ok(self
            .shell(&format!("getprop {name}"))
            .await?
            .trim()
            .to_string())
    }

    /// True when adb can see the device on this serial.
    pub async fn attached(&self) -> bool {
        run(&self.bin, ["devices"], Duration::from_secs(10))
            .await
            .is_ok_and(|out| {
                out.lines()
                    .any(|l| l.split_whitespace().next() == Some(self.serial.as_str()))
            })
    }

    /// Waits until Android reports boot completed and the package manager answers.
    pub async fn wait_booted(&self, timeout: Duration) -> Result<()> {
        wait_until(
            "Android to boot",
            timeout,
            Duration::from_secs(1),
            || async {
                self.getprop("sys.boot_completed")
                    .await
                    .is_ok_and(|v| v == "1")
                    && self
                        .shell("pm path android")
                        .await
                        .is_ok_and(|v| v.contains("package:"))
            },
        )
        .await
    }

    /// Console command through `adb emu`; the console answers `OK` on success.
    pub async fn emu(&self, args: &[&str]) -> Result<String> {
        let mut all = vec!["emu"];
        all.extend_from_slice(args);
        let out = self.cmd(&all, Duration::from_secs(120)).await?;
        if out.lines().any(|l| l.trim().starts_with("KO")) {
            bail!(
                "emulator console refused `{}`: {}",
                args.join(" "),
                out.trim()
            );
        }
        Ok(out)
    }

    pub async fn install(&self, apk: &Path) -> Result<()> {
        let apk = apk.to_str().context("app path is not UTF-8")?;
        let out = self
            .cmd(&["install", "-r", "-g", apk], Duration::from_secs(600))
            .await?;
        if !out.contains("Success") {
            bail!("adb install did not succeed: {}", out.trim());
        }
        Ok(())
    }

    /// Starts `screenrecord` on the device with no time limit.
    pub async fn start_recording(&self, local: PathBuf) -> Result<Recording> {
        let script = format!(
            "rm -f {REMOTE_VIDEO}; echo $$; exec screenrecord --time-limit 0 --bit-rate 4M {REMOTE_VIDEO}"
        );
        let mut child = Command::new(&self.bin)
            .args(["-s", &self.serial, "shell", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("starting screenrecord")?;
        let stdout = child.stdout.take().context("no stdout from adb")?;
        let mut lines = BufReader::new(stdout).lines();
        let first = tokio::time::timeout(Duration::from_secs(15), lines.next_line())
            .await
            .context("screenrecord did not start")??
            .unwrap_or_default();
        let remote_pid = first.trim().to_string();
        if remote_pid.is_empty() || !remote_pid.chars().all(|c| c.is_ascii_digit()) {
            bail!("screenrecord did not report its pid: {first:?}");
        }
        Ok(Recording {
            child,
            remote_pid,
            local,
        })
    }

    /// Stops the recording, pulls the video and returns its local path.
    pub async fn stop_recording(&self, mut rec: Recording) -> Result<PathBuf> {
        let _ = self.shell(&format!("kill -2 {}", rec.remote_pid)).await;
        interrupt(&mut rec.child, Duration::from_secs(15)).await?;
        // screenrecord finishes the file after the signal; wait for it to go away.
        let pid = rec.remote_pid.clone();
        let _ = wait_until(
            "screenrecord to exit",
            Duration::from_secs(15),
            Duration::from_millis(300),
            || async {
                self.shell(&format!("kill -0 {pid} 2>/dev/null && echo alive"))
                    .await
                    .is_ok_and(|o| !o.contains("alive"))
            },
        )
        .await;
        let local = rec.local.to_str().context("video path is not UTF-8")?;
        self.cmd(&["pull", REMOTE_VIDEO, local], Duration::from_secs(300))
            .await
            .context("pulling the session video")?;
        Ok(rec.local)
    }

    pub async fn logcat(&self, out: &Path) -> Result<()> {
        let log = self
            .cmd(
                &["logcat", "-d", "-v", "threadtime"],
                Duration::from_secs(60),
            )
            .await?;
        tokio::fs::write(out, log).await?;
        Ok(())
    }

    /// Live view: the screen as H.264 from `screenrecord`, turned into MJPEG by ffmpeg.
    /// `screenrecord` only emits frames when the screen changes.
    pub fn frames(&self) -> Result<Frames> {
        let mut rec = Command::new(&self.bin)
            .args([
                "-s",
                &self.serial,
                "exec-out",
                "screenrecord",
                "--time-limit",
                "0",
            ])
            .args(["--output-format=h264", "--bit-rate", "4M", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("starting screenrecord for the live view")?;
        let h264: Stdio = rec
            .stdout
            .take()
            .context("no screenrecord output")?
            .try_into()
            .context("piping screenrecord into ffmpeg")?;
        let mut ffmpeg = Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-fflags",
                "nobuffer",
                "-flags",
                "low_delay",
            ])
            .args([
                "-probesize",
                "32",
                "-analyzeduration",
                "0",
                "-f",
                "h264",
                "-i",
                "pipe:0",
            ])
            .args([
                "-vf",
                "scale=-2:'min(1280,ih)'",
                "-q:v",
                "7",
                "-f",
                "mpjpeg",
                "pipe:1",
            ])
            .stdin(h264)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("starting ffmpeg for the live view; is ffmpeg installed?")?;
        let out = ffmpeg.stdout.take().context("no ffmpeg output")?;
        let bytes = tokio_util::io::ReaderStream::new(out);
        // The children live as long as the stream; dropping it (client gone) kills both.
        let keep = (rec, ffmpeg);
        let frames = crate::mjpeg::parse_stream(bytes).map(move |f| {
            let _ = &keep;
            f
        });
        Ok(frames.boxed())
    }
}
