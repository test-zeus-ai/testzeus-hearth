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
    fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.url.trim_end_matches('/'))
    }

    fn auth(&self) -> String {
        format!("Bearer {}", self.key)
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        let resp = ureq::get(self.endpoint(path))
            .header("authorization", &self.auth())
            .config()
            .http_status_as_error(false)
            .build()
            .call();
        self.answer(resp)
    }

    /// `POST` a JSON body (an empty object when `body` is `None`) and read the JSON answer.
    pub fn post(&self, path: &str, body: Option<&Value>) -> Result<Value> {
        let empty = Value::Object(Default::default());
        let resp = ureq::post(self.endpoint(path))
            .header("authorization", &self.auth())
            .config()
            .http_status_as_error(false)
            .build()
            .send_json(body.unwrap_or(&empty));
        self.answer(resp)
    }

    /// `PUT` a JSON body and read the JSON answer.
    pub fn put(&self, path: &str, body: &Value) -> Result<Value> {
        let resp = ureq::put(self.endpoint(path))
            .header("authorization", &self.auth())
            .config()
            .http_status_as_error(false)
            .build()
            .send_json(body);
        self.answer(resp)
    }

    /// `DELETE` and read the JSON answer (`null` when empty).
    pub fn delete_json(&self, path: &str) -> Result<Value> {
        let resp = ureq::delete(self.endpoint(path))
            .header("authorization", &self.auth())
            .config()
            .http_status_as_error(false)
            .build()
            .call();
        self.answer(resp)
    }

    /// The JSON body of a successful answer; the farm's error message otherwise.
    fn answer(&self, resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value> {
        let mut resp = resp.with_context(|| format!("cannot reach the farm at {}", self.url))?;
        let body: Value = resp.body_mut().read_json().unwrap_or_default();
        if !resp.status().is_success() {
            bail!(
                "{} ({})",
                body["error"]["message"]
                    .as_str()
                    .unwrap_or("request failed"),
                resp.status()
            );
        }
        Ok(body)
    }

    fn delete(&self, path: &str) -> Result<()> {
        let mut resp = ureq::delete(self.endpoint(path))
            .header("authorization", &self.auth())
            .config()
            .http_status_as_error(false)
            .build()
            .call()
            .with_context(|| format!("cannot reach the farm at {}", self.url))?;
        if !resp.status().is_success() {
            let body: Value = resp.body_mut().read_json().unwrap_or_default();
            bail!(
                "{}",
                body["error"]["message"]
                    .as_str()
                    .unwrap_or("request failed")
            );
        }
        Ok(())
    }

    fn download(&self, path: &str, to: &Path) -> Result<u64> {
        let resp = ureq::get(self.endpoint(path))
            .header("authorization", &self.auth())
            .call()
            .with_context(|| format!("cannot download {path}"))?;
        let mut file =
            std::fs::File::create(to).with_context(|| format!("cannot write {}", to.display()))?;
        Ok(std::io::copy(
            &mut resp.into_body().into_reader(),
            &mut file,
        )?)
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
    print!("{}", pool_table(&pools));
    for hint in crate::hosts::view::shortage_hints(&pools) {
        println!("\n{hint}");
    }
    Ok(())
}

/// The `hearth status` pool table. Columns are as wide as their longest cell, so long device names
/// ("iPad Air 11-inch (M4) 27.2") keep the numbers lined up.
fn pool_table(pools: &Value) -> String {
    let header = [
        "POOL",
        "KIND",
        "PROTOCOL",
        "ENGINE/DEVICE",
        "READY",
        "BUSY",
        "QUEUED",
        "MAX",
    ];
    let mut rows: Vec<[String; 8]> = vec![header.map(String::from)];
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
        let text = |k: &str| p[k].as_str().unwrap_or("").to_string();
        rows.push([
            text("name"),
            text("kind"),
            text("protocol"),
            what.trim().to_string(),
            p["ready"].to_string(),
            p["leased"].to_string(),
            p["queued"].to_string(),
            p["maxSessions"].to_string(),
        ]);
    }
    let width = |c: usize| rows.iter().map(|r| r[c].chars().count()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..8).map(width).collect();
    let mut out = String::new();
    for r in &rows {
        let cells: Vec<String> = r
            .iter()
            .enumerate()
            .map(|(i, c)| {
                // Text columns are left-aligned, the counts right-aligned.
                if i < 4 {
                    format!("{c:<w$}", w = widths[i])
                } else {
                    format!("{c:>w$}", w = widths[i])
                }
            })
            .collect();
        out.push_str(cells.join("  ").trim_end());
        out.push('\n');
    }
    out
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

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn ago(ms: u64) -> String {
    let s = now_ms().saturating_sub(ms) / 1000;
    match s {
        0..60 => format!("{s}s ago"),
        60..3600 => format!("{}m ago", s / 60),
        3600..86_400 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

fn duration(s: &Value) -> String {
    let (Some(start), Some(end)) = (
        s["startedMs"].as_u64(),
        s["endedMs"].as_u64().or_else(|| {
            s["startedMs"].as_u64().map(|_| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0)
            })
        }),
    ) else {
        return "-".into();
    };
    let secs = end.saturating_sub(start) / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m{:02}s", secs / 60, secs % 60)
    }
}

/// `hearth sessions`.
pub fn sessions(farm: &Farm, state: Option<&str>, limit: u32, json: bool) -> Result<()> {
    let mut path = format!("/api/sessions?limit={limit}");
    if let Some(s) = state {
        path.push_str(&format!("&state={s}"));
    }
    let list = farm.get(&path)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    println!(
        "{:<34} {:<9} {:<9} {:<11} {:<17} {:<10} {:>8}  ARTIFACTS",
        "SESSION", "STATE", "ENGINE", "PROTOCOL", "POOL", "STARTED", "TOOK"
    );
    for s in list.as_array().into_iter().flatten() {
        println!(
            "{:<34} {:<9} {:<9} {:<11} {:<17} {:<10} {:>8}  {}",
            s["id"].as_str().unwrap_or(""),
            s["state"].as_str().unwrap_or(""),
            s["engine"].as_str().unwrap_or(""),
            s["protocol"].as_str().unwrap_or(""),
            s["pool"].as_str().unwrap_or(""),
            s["createdMs"].as_u64().map(ago).unwrap_or_default(),
            duration(s),
            s["artifacts"]
                .as_array()
                .map(|a| a
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(","))
                .unwrap_or_default()
        );
    }
    Ok(())
}

/// `hearth session <id>`.
pub fn session(farm: &Farm, id: &str, json: bool) -> Result<()> {
    let s = farm.get(&format!("/api/sessions/{id}"))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&s)?);
        return Ok(());
    }
    for (label, key) in [
        ("Session", "id"),
        ("State", "state"),
        ("Engine", "engine"),
        ("Protocol", "protocol"),
        ("Pool", "pool"),
        ("Name", "name"),
        ("Client", "client"),
        ("Error", "error"),
        ("Files lost", "artifactError"),
    ] {
        if let Some(v) = s[key].as_str() {
            println!("{label:<10} {v}");
        }
    }
    println!("{:<10} {}", "Took", duration(&s));
    for a in s["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        println!(
            "{:<10} {}",
            "Artifact",
            farm.endpoint(&format!("/api/sessions/{id}/artifacts/{a}"))
        );
    }
    println!("{:<10} {}", "UI", farm.endpoint(&format!("/sessions/{id}")));
    Ok(())
}

/// `hearth stop <id>`.
pub fn stop(farm: &Farm, id: &str) -> Result<()> {
    farm.delete(&format!("/api/sessions/{id}"))?;
    println!("stopping {id}");
    Ok(())
}

/// `hearth artifacts <id>`: downloads every artifact of a session into `dir`.
pub fn artifacts(farm: &Farm, id: &str, dir: &Path) -> Result<()> {
    let s = farm.get(&format!("/api/sessions/{id}"))?;
    let names: Vec<String> = s["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    if let Some(lost) = s["artifactError"].as_str() {
        eprintln!("some files of session {id} were lost: {lost}");
    }
    if names.is_empty() {
        println!("session {id} has no artifacts (yet)");
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    for name in names {
        if name.contains(['/', '\\']) || name.starts_with('.') {
            continue;
        }
        let to = dir.join(&name);
        let n = farm.download(&format!("/api/sessions/{id}/artifacts/{name}"), &to)?;
        println!("{} ({} kB)", to.display(), n / 1024);
    }
    Ok(())
}

/// `hearth app list`.
pub fn apps(farm: &Farm) -> Result<()> {
    let list = farm.get("/api/apps")?;
    println!("{:<30} {:>10}  REF", "NAME", "SIZE");
    for a in list.as_array().into_iter().flatten() {
        println!(
            "{:<30} {:>9}k  {}",
            a["name"].as_str().unwrap_or(""),
            a["size"].as_u64().unwrap_or(0) / 1024,
            a["ref"].as_str().unwrap_or("")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pool_table_keeps_columns_lined_up_for_long_device_names() {
        let pools = json!([
            {"name": "chromium", "kind": "browser", "protocol": "playwright", "engine": "chromium",
             "playwrightVersion": "1.65", "ready": 2, "leased": 0, "queued": 0, "maxSessions": 50},
            {"name": "ipadair11-ios27", "kind": "device", "protocol": "appium",
             "deviceName": "iPad Air 11-inch (M4)", "osVersion": "27.2",
             "ready": 1, "leased": 0, "queued": 0, "maxSessions": 10}
        ]);
        let table = pool_table(&pools);
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[2].contains("iPad Air 11-inch (M4) 27.2"));
        // Every row ends its READY column at the same place.
        let ready_end = |l: &str, n: &str| l.find(&format!("{n}  ")).map(|i| i + n.len());
        let header_end = lines[0].find("READY").unwrap() + "READY".len();
        assert_eq!(ready_end(lines[1], "2"), Some(header_end));
        assert_eq!(ready_end(lines[2], "1"), Some(header_end));
    }
}
