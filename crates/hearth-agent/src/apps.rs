//! A small on-disk cache of uploaded apps, keyed by SHA-256, least recently used out first.

use std::collections::VecDeque;
use std::path::PathBuf;

use anyhow::{Result, bail};
use tokio::sync::Mutex;

use crate::gateway::Gateway;
use crate::model::is_sha256;

/// Recency order of cached keys, most recent last.
#[derive(Debug, Default)]
pub struct Lru {
    order: VecDeque<String>,
    capacity: usize,
}

impl Lru {
    pub fn new(capacity: usize) -> Self {
        Self {
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn contains(&self, key: &str) -> bool {
        self.order.iter().any(|k| k == key)
    }

    /// Marks `key` as just used (adding it if new) and returns the keys pushed out.
    pub fn touch(&mut self, key: &str) -> Vec<String> {
        self.order.retain(|k| k != key);
        self.order.push_back(key.to_string());
        let mut evicted = Vec::new();
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                evicted.push(old);
            }
        }
        evicted
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

pub struct AppCache {
    dir: PathBuf,
    lru: Mutex<Lru>,
}

impl AppCache {
    pub fn new(dir: PathBuf, capacity: usize) -> Self {
        Self {
            dir,
            lru: Mutex::new(Lru::new(capacity)),
        }
    }

    /// Local path of the app, downloading it from the gateway when it is not cached. `name`
    /// (the uploaded file name) only contributes its extension, which tools such as `adb
    /// install` care about.
    pub async fn get(&self, gateway: &Gateway, sha256: &str, name: &str) -> Result<PathBuf> {
        if !is_sha256(sha256) {
            bail!("app sha256 must be 64 lowercase hex characters");
        }
        let path = self.dir.join(format!("{sha256}.{}", extension(name)));
        // One download at a time keeps the cache simple; apps are few and reused.
        let mut lru = self.lru.lock().await;
        if !(lru.contains(sha256) && path.is_file()) {
            tokio::fs::create_dir_all(&self.dir).await?;
            gateway.download_app(sha256, &path).await?;
        }
        for old in lru.touch(sha256) {
            self.remove(&old).await;
        }
        Ok(path)
    }

    async fn remove(&self, sha256: &str) {
        let Ok(mut entries) = tokio::fs::read_dir(&self.dir).await else {
            return;
        };
        while let Ok(Some(e)) = entries.next_entry().await {
            if e.file_name().to_string_lossy().starts_with(sha256) {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
}

/// A safe file extension taken from the uploaded name (`apk`, `zip`, `app`...).
pub fn extension(name: &str) -> String {
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("bin");
    if !ext.is_empty() && ext.len() <= 8 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        ext.to_ascii_lowercase()
    } else {
        "bin".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used() {
        let mut lru = Lru::new(2);
        assert!(lru.touch("a").is_empty());
        assert!(lru.touch("b").is_empty());
        assert!(lru.touch("a").is_empty()); // a is now most recent
        assert_eq!(lru.touch("c"), vec!["b".to_string()]);
        assert!(lru.contains("a") && lru.contains("c") && !lru.contains("b"));
        assert_eq!(lru.len(), 2);
    }

    #[test]
    fn capacity_is_at_least_one() {
        let mut lru = Lru::new(0);
        assert!(lru.touch("a").is_empty());
        assert_eq!(lru.touch("b"), vec!["a".to_string()]);
    }

    #[test]
    fn extensions_are_sanitised() {
        assert_eq!(extension("My App.APK"), "apk");
        assert_eq!(extension("app.zip"), "zip");
        assert_eq!(extension("noext"), "bin");
        assert_eq!(extension("x./../../etc"), "bin");
    }
}
