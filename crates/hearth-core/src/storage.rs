//! Object storage for artifacts: S3 or anything that speaks its API (MinIO, GCS, R2, ...).

use std::sync::Arc;

use anyhow::{Context, Result};
use object_store::ObjectStore;
use object_store::aws::AmazonS3Builder;

#[derive(Debug, Clone, clap::Args)]
pub struct StorageConfig {
    /// Bucket for artifacts. Empty disables uploads (files stay on the pod and are lost).
    #[arg(long, env = "HEARTH_S3_BUCKET", default_value = "")]
    pub bucket: String,
    /// S3-compatible endpoint, e.g. `http://hearth-minio:9000`. Empty means AWS.
    #[arg(long, env = "HEARTH_S3_ENDPOINT", default_value = "")]
    pub endpoint: String,
    #[arg(long, env = "HEARTH_S3_REGION", default_value = "us-east-1")]
    pub region: String,
}

pub fn open(cfg: &StorageConfig) -> Result<Option<Arc<dyn ObjectStore>>> {
    if cfg.bucket.is_empty() {
        return Ok(None);
    }
    // Credentials come from the usual AWS_* variables or the pod's workload identity.
    let mut b = AmazonS3Builder::from_env()
        .with_bucket_name(&cfg.bucket)
        .with_region(&cfg.region);
    if !cfg.endpoint.is_empty() {
        b = b
            .with_endpoint(&cfg.endpoint)
            .with_allow_http(cfg.endpoint.starts_with("http://"))
            .with_virtual_hosted_style_request(false);
    }
    Ok(Some(Arc::new(
        b.build().context("cannot set up object storage")?,
    )))
}

/// Where a session's artifacts live: `<team>/<yyyy-mm-dd>/<session>`.
pub fn artifact_prefix(team: &str, session: &str, created_ms: u64) -> String {
    let date = time::OffsetDateTime::from_unix_timestamp((created_ms / 1000) as i64)
        .map(|t| t.date().to_string())
        .unwrap_or_else(|_| "unknown".into());
    format!("{team}/{date}/{session}")
}

#[cfg(test)]
mod tests {
    use super::artifact_prefix;

    #[test]
    fn prefix_groups_by_team_and_day() {
        assert_eq!(
            artifact_prefix("qa", "s1", 1_796_000_000_000),
            "qa/2026-11-30/s1"
        );
    }
}
