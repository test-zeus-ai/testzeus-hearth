//! Files of sessions the farm did not take. They stay on the host for a while, so that whoever
//! runs it can still get a recording that was worth keeping.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Result;

/// How long a session's files are kept.
const MAX_AGE: Duration = Duration::from_secs(24 * 3600);
/// How much is kept in all. The newest session stays whatever its size.
const MAX_BYTES: u64 = 1024 * 1024 * 1024;

pub struct Unsent {
    dir: PathBuf,
    max_age: Duration,
    max_bytes: u64,
}

impl Unsent {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            max_age: MAX_AGE,
            max_bytes: MAX_BYTES,
        }
    }

    /// Moves a session's directory here and drops what is too old or too much. What cannot be moved
    /// is deleted: nothing would clear it later.
    pub async fn keep(&self, session_dir: &Path, session: &str) {
        let kept = self.dir.join(session);
        let moved = async {
            tokio::fs::create_dir_all(&self.dir).await?;
            tokio::fs::rename(session_dir, &kept).await?;
            anyhow::Ok(())
        };
        match moved.await {
            Ok(()) => tracing::info!(session, path = %kept.display(), "files kept on this host"),
            Err(e) => tracing::error!(
                session,
                error = format!("{e:#}"),
                "cannot keep the files; deleting them"
            ),
        }
        self.prune().await;
    }

    /// Drops what is too old or too much.
    pub async fn prune(&self) {
        if let Err(e) = self.try_prune().await {
            tracing::warn!(error = format!("{e:#}"), "cannot clear old unsent files");
        }
    }

    async fn try_prune(&self) -> Result<()> {
        let mut sessions = Vec::new();
        let mut entries = match tokio::fs::read_dir(&self.dir).await {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        while let Some(entry) = entries.next_entry().await? {
            let meta = entry.metadata().await?;
            if meta.is_dir() {
                let size = size_of(&entry.path()).await?;
                sessions.push((meta.modified()?, entry.path(), size));
            }
        }
        // Newest first, so that they are the ones to fit.
        sessions.sort_by_key(|(modified, ..)| std::cmp::Reverse(*modified));
        let now = SystemTime::now();
        let mut total = 0;
        for (i, (modified, path, size)) in sessions.into_iter().enumerate() {
            let old = now.duration_since(modified).unwrap_or_default() > self.max_age;
            let fits = i == 0 || total + size <= self.max_bytes;
            if old || !fits {
                tokio::fs::remove_dir_all(&path).await?;
            } else {
                total += size;
            }
        }
        Ok(())
    }
}

/// The size of the files directly in `dir`; sessions have no deeper ones.
async fn size_of(dir: &Path) -> Result<u64> {
    let mut size = 0;
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        size += entry.metadata().await?.len();
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn keep(unsent: &Unsent, work: &Path, session: &str, bytes: usize) {
        let dir = work.join("sessions").join(session);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("video.mp4"), vec![0; bytes]).expect("file");
        unsent.keep(&dir, session).await;
        assert!(!dir.exists(), "moved, not copied");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    fn kept(unsent: &Unsent) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(&unsent.dir)
            .expect("dir")
            .map(|e| e.expect("entry").file_name().into_string().expect("utf-8"))
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn the_oldest_go_when_there_is_too_much() {
        let work = tempfile::tempdir().expect("tmp");
        let unsent = Unsent {
            max_bytes: 250,
            ..Unsent::new(work.path().join("unsent"))
        };
        for session in ["c", "b", "a"] {
            keep(&unsent, work.path(), session, 100).await;
        }
        assert_eq!(kept(&unsent), ["a", "b"]);
    }

    #[tokio::test]
    async fn a_session_that_is_too_big_costs_only_what_does_not_fit() {
        let work = tempfile::tempdir().expect("tmp");
        let unsent = Unsent {
            max_bytes: 250,
            ..Unsent::new(work.path().join("unsent"))
        };
        keep(&unsent, work.path(), "small", 100).await;
        keep(&unsent, work.path(), "huge", 300).await;
        assert_eq!(kept(&unsent), ["huge"], "the newest stays");
        keep(&unsent, work.path(), "new", 100).await;
        keep(&unsent, work.path(), "newer", 100).await;
        assert_eq!(kept(&unsent), ["new", "newer"]);
    }

    #[tokio::test]
    async fn old_sessions_go() {
        let work = tempfile::tempdir().expect("tmp");
        let unsent = Unsent {
            max_age: Duration::from_millis(300),
            ..Unsent::new(work.path().join("unsent"))
        };
        // Nothing was kept yet.
        unsent.prune().await;
        keep(&unsent, work.path(), "a", 1).await;
        assert_eq!(kept(&unsent), ["a"]);
        // Finder leaves such files behind.
        std::fs::write(unsent.dir.join(".DS_Store"), "").expect("file");
        tokio::time::sleep(Duration::from_millis(400)).await;
        unsent.prune().await;
        assert_eq!(kept(&unsent), [".DS_Store"]);
    }
}
