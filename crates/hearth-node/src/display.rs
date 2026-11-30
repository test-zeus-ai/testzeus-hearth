//! The pod's virtual screen (Xvfb) and its screen recorder (ffmpeg).
//!
//! Browsers run headed on the virtual screen, so one recorder works the same for every engine.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

#[derive(Debug, Clone, clap::Args)]
pub struct DisplayConfig {
    #[arg(long, env = "HEARTH_DISPLAY", default_value = ":99")]
    pub display: String,
    #[arg(long, env = "HEARTH_SCREEN_WIDTH", default_value_t = 1280)]
    pub width: u32,
    #[arg(long, env = "HEARTH_SCREEN_HEIGHT", default_value_t = 800)]
    pub height: u32,
    /// Frames per second of the session video.
    #[arg(long, env = "HEARTH_VIDEO_FPS", default_value_t = 10)]
    pub fps: u32,
}

/// Starts Xvfb and waits until its socket exists.
pub async fn start_xvfb(cfg: &DisplayConfig) -> Result<Child> {
    let child = Command::new("Xvfb")
        .arg(&cfg.display)
        .args(["-screen", "0", &format!("{}x{}x24", cfg.width, cfg.height)])
        .args(["-nolisten", "tcp", "-ac"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("cannot start Xvfb")?;
    let socket = PathBuf::from(format!(
        "/tmp/.X11-unix/X{}",
        cfg.display.trim_start_matches(':')
    ));
    for _ in 0..100 {
        if socket.exists() {
            return Ok(child);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!("Xvfb did not start on {}", cfg.display)
}

/// A running screen recording.
pub struct Recorder {
    child: Child,
    path: PathBuf,
    started: std::time::Instant,
}

/// Shorter recordings may hold no complete frame.
const MIN_RECORDING: Duration = Duration::from_millis(1500);

impl Recorder {
    pub fn start(cfg: &DisplayConfig, out_dir: &Path) -> Result<Self> {
        let path = out_dir.join("video.mp4");
        let child = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "x11grab", "-draw_mouse", "1"])
            .args(["-framerate", &cfg.fps.to_string()])
            .args(["-video_size", &format!("{}x{}", cfg.width, cfg.height)])
            .args(["-i", &format!("{}.0", cfg.display)])
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
            ])
            .args(["-crf", "30", "-pix_fmt", "yuv420p"])
            // A keyframe every second, so even a short recording has a complete fragment.
            .args(["-g", &cfg.fps.to_string()])
            // Fragmented MP4 stays playable even if ffmpeg is killed before it finishes.
            .args(["-movflags", "+frag_keyframe+empty_moov+default_base_moof"])
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .context("cannot start ffmpeg")?;
        Ok(Self {
            child,
            path,
            started: std::time::Instant::now(),
        })
    }

    /// Asks ffmpeg to finish the file, killing it if it takes too long.
    pub async fn stop(mut self) -> PathBuf {
        if let Some(rest) = MIN_RECORDING.checked_sub(self.started.elapsed()) {
            tokio::time::sleep(rest).await;
        }
        // On a busy node ffmpeg can start late; give it a few seconds to write its first frames.
        for _ in 0..50 {
            let written = tokio::fs::metadata(&self.path)
                .await
                .map(|m| m.len())
                .unwrap_or(0);
            if written > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if let Some(mut stdin) = self.child.stdin.take() {
            let _ = stdin.write_all(b"q").await;
            let _ = stdin.flush().await;
        }
        if tokio::time::timeout(Duration::from_secs(20), self.child.wait())
            .await
            .is_err()
        {
            tracing::warn!("ffmpeg did not stop in time; killing it");
            let _ = self.child.kill().await;
        }
        self.path
    }
}
