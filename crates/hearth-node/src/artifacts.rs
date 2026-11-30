//! Uploads a finished session's files to object storage.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};

use object_store::ObjectStore;
use object_store::buffered::BufWriter;
use object_store::path::Path as ObjectPath;
use tokio::io::AsyncWriteExt;

/// Streams every regular file in `dir` to `prefix/<name>` and returns the names uploaded.
pub async fn upload_dir(
    store: &Arc<dyn ObjectStore>,
    dir: &Path,
    prefix: &str,
) -> Result<Vec<String>> {
    let mut uploaded = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        if !entry.file_type().await?.is_file() || entry.metadata().await?.len() == 0 {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let dest = ObjectPath::from(format!("{prefix}/{name}"));
        let mut src = tokio::fs::File::open(entry.path()).await?;
        let mut writer = BufWriter::new(store.clone(), dest);
        tokio::io::copy(&mut src, &mut writer)
            .await
            .with_context(|| format!("uploading {name}"))?;
        writer
            .shutdown()
            .await
            .with_context(|| format!("finishing upload of {name}"))?;
        uploaded.push(name);
    }
    uploaded.sort();
    Ok(uploaded)
}

/// `<team>/<yyyy-mm-dd>/<session>`.
pub fn prefix(team: &str, session: &str, created_ms: u64) -> String {
    let date = time::OffsetDateTime::from_unix_timestamp((created_ms / 1000) as i64)
        .map(|t| t.date().to_string())
        .unwrap_or_else(|_| "unknown".into());
    format!("{team}/{date}/{session}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_groups_by_team_and_day() {
        assert_eq!(prefix("qa", "s1", 1_796_000_000_000), "qa/2026-11-30/s1");
    }
}
