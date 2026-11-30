//! The farm `hearth` talks to. `hearth up` saves where it installed the farm; other commands use
//! that, unless `--url`/`--key` or `HEARTH_URL`/`HEARTH_KEY` say otherwise.

use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::kube;
use crate::remote::Farm;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    /// `local`, `aws` or `gcp`.
    pub kind: String,
    /// The gateway's URL.
    pub url: String,
    /// kubectl context of the cluster.
    pub context: String,
    pub namespace: String,
    pub release: String,
    /// Cloud details needed by `hearth down`.
    #[serde(default)]
    pub cluster: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub project: String,
}

fn config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME")
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("hearth");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".config").join("hearth")
}

pub fn path() -> PathBuf {
    config_dir().join("profile.json")
}

pub fn load() -> Option<Profile> {
    let text = std::fs::read_to_string(path()).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn save(p: &Profile) -> Result<()> {
    let file = path();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&file, serde_json::to_string_pretty(p)?)
        .with_context(|| format!("cannot write {}", file.display()))
}

/// Where the farm is and who we are: flags, then environment, then the saved profile (reading the
/// "default" team's key from the cluster).
#[derive(Debug, Clone, clap::Args)]
pub struct FarmArgs {
    /// The farm's URL (default: the one `hearth up` saved, or http://localhost:8080).
    #[arg(long, env = "HEARTH_URL")]
    pub url: Option<String>,
    /// An API key (default: the "default" team's key from the saved cluster).
    #[arg(long, env = "HEARTH_KEY", hide_env_values = true)]
    pub key: Option<String>,
}

impl FarmArgs {
    pub fn farm(self) -> Result<Farm> {
        let saved = load();
        let url = self
            .url
            .filter(|u| !u.trim().is_empty())
            .or_else(|| saved.as_ref().map(|p| p.url.clone()))
            .unwrap_or_else(|| "http://localhost:8080".into());
        // An empty HEARTH_KEY (as `${HEARTH_KEY:-}` expands to) counts as unset.
        let key = match self.key.filter(|k| !k.trim().is_empty()) {
            Some(k) => k,
            None => {
                let p = saved
                    .context("no API key: set HEARTH_KEY, pass --key, or run `hearth up` first")?;
                kube::team_key(&p, "default")?
            }
        };
        Ok(Farm { url, key })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_round_trips() {
        let p = Profile {
            kind: "aws".into(),
            url: "http://lb".into(),
            context: "c".into(),
            namespace: "hearth".into(),
            release: "hearth".into(),
            cluster: "x".into(),
            region: "r".into(),
            project: String::new(),
        };
        let text = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<Profile>(&text).unwrap(), p);
    }
}
