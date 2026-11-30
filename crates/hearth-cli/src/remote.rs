//! Commands that talk to a running farm over its HTTP API.

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::Value;

/// Where the farm is and who we are.
pub struct Farm {
    pub url: String,
    pub key: String,
}

impl Farm {
    fn get(&self, path: &str) -> Result<Value> {
        let mut resp = ureq::get(format!("{}{path}", self.url.trim_end_matches('/')))
            .header("authorization", &format!("Bearer {}", self.key))
            .call()
            .with_context(|| format!("cannot reach the farm at {}", self.url))?;
        Ok(resp.body_mut().read_json()?)
    }
}

/// `hearth status`: pools, their capacity and queues.
pub fn status(farm: &Farm) -> Result<()> {
    let me = farm.get("/api/me")?;
    let pools = farm.get("/api/pools")?;
    let limit = me["maxSessions"].as_u64().unwrap_or(0);
    println!(
        "team {}: {} running{}\n",
        me["team"].as_str().unwrap_or("?"),
        me["activeSessions"],
        if limit > 0 {
            format!(" of {limit}")
        } else {
            String::new()
        }
    );
    println!(
        "{:<22} {:<8} {:<11} {:<18} {:>5} {:>5} {:>6} {:>5}",
        "POOL", "KIND", "PROTOCOL", "ENGINE/DEVICE", "READY", "BUSY", "QUEUED", "MAX"
    );
    for p in pools.as_array().into_iter().flatten() {
        let what = p["engine"]
            .as_str()
            .map(|e| format!("{e} {}", p["playwrightVersion"].as_str().unwrap_or("")))
            .unwrap_or_else(|| {
                format!(
                    "{} {}",
                    p["deviceName"].as_str().unwrap_or(""),
                    p["osVersion"].as_str().unwrap_or("")
                )
            });
        println!(
            "{:<22} {:<8} {:<11} {:<18} {:>5} {:>5} {:>6} {:>5}",
            p["name"].as_str().unwrap_or(""),
            p["kind"].as_str().unwrap_or(""),
            p["protocol"].as_str().unwrap_or(""),
            what.trim(),
            p["ready"].to_string(),
            p["leased"].to_string(),
            p["queued"].to_string(),
            p["maxSessions"].to_string()
        );
    }
    Ok(())
}

/// `hearth app upload <file>`: uploads an app and prints its `hearth:app:` reference.
pub fn upload_app(farm: &Farm, file: &Path) -> Result<()> {
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .context("the app path has no file name")?;
    // Streamed from disk: apps can be large.
    let body =
        std::fs::File::open(file).with_context(|| format!("cannot read {}", file.display()))?;
    let mut resp = ureq::post(format!("{}/api/apps", farm.url.trim_end_matches('/')))
        .header("authorization", &format!("Bearer {}", farm.key))
        .header("x-filename", name)
        .config()
        .http_status_as_error(false)
        .build()
        .send(body)
        .with_context(|| format!("cannot reach the farm at {}", farm.url))?;
    let body: Value = resp.body_mut().read_json().unwrap_or_default();
    if !resp.status().is_success() {
        bail!(
            "{}",
            body["error"]["message"].as_str().unwrap_or("upload failed")
        );
    }
    println!("{}", body["ref"].as_str().unwrap_or_default());
    Ok(())
}
