//! What this host can run, reported to the farm so people pick devices from what is really
//! installed: cores, memory, simulator runtimes and device types, Android virtual devices.

use std::path::Path;
use std::time::Duration;

use hearth_core::hosts::HostFacts;
use serde::Deserialize;

use crate::process::run;

const QUICK: Duration = Duration::from_secs(30);

/// Gathers the facts. Anything that cannot be read is left empty rather than failing.
pub async fn gather(sdk_root: Option<&Path>) -> HostFacts {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        other => other,
    }
    .to_string();
    let (cpus, memory_mb) = cpu_and_memory().await;
    let mut facts = HostFacts {
        os,
        arch: std::env::consts::ARCH.to_string(),
        cpus,
        memory_mb,
        agent_version: env!("CARGO_PKG_VERSION").to_string(),
        ..Default::default()
    };
    if cfg!(target_os = "macos") {
        facts.xcode = run("xcodebuild", ["-version"], QUICK)
            .await
            .ok()
            .and_then(|o| o.lines().next().map(str::to_string));
        if let Ok(out) = run("xcrun", ["simctl", "list", "-j", "runtimes"], QUICK).await {
            let (runtimes, types) = parse_runtimes(&out);
            facts.ios_runtimes = runtimes;
            facts.ios_device_types = types;
        }
    }
    facts.android_avds = list_avds(sdk_root).await;
    facts
}

async fn cpu_and_memory() -> (u32, u64) {
    if cfg!(target_os = "macos") {
        let cpus = run("sysctl", ["-n", "hw.ncpu"], QUICK)
            .await
            .ok()
            .and_then(|o| o.trim().parse().ok())
            .unwrap_or(0);
        let mem = run("sysctl", ["-n", "hw.memsize"], QUICK)
            .await
            .ok()
            .and_then(|o| o.trim().parse::<u64>().ok())
            .unwrap_or(0);
        return (cpus, mem / (1024 * 1024));
    }
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(0);
    let mem = tokio::fs::read_to_string("/proc/meminfo")
        .await
        .ok()
        .map(|t| parse_meminfo_mb(&t))
        .unwrap_or(0);
    (cpus, mem)
}

fn parse_meminfo_mb(text: &str) -> u64 {
    text.lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kb| kb / 1024)
        .unwrap_or(0)
}

#[derive(Deserialize)]
struct Runtimes {
    runtimes: Vec<RuntimeEntry>,
}

#[derive(Deserialize)]
struct RuntimeEntry {
    name: String,
    #[serde(default)]
    platform: String,
    #[serde(rename = "isAvailable", default)]
    is_available: bool,
    #[serde(rename = "supportedDeviceTypes", default)]
    supported: Vec<TypeEntry>,
}

#[derive(Deserialize)]
struct TypeEntry {
    name: String,
    #[serde(rename = "productFamily", default)]
    family: String,
}

/// Available iOS runtimes and the iPhone and iPad types they run.
pub fn parse_runtimes(json: &str) -> (Vec<String>, Vec<String>) {
    let Ok(list) = serde_json::from_str::<Runtimes>(json) else {
        return (Vec::new(), Vec::new());
    };
    let mut runtimes = Vec::new();
    let mut types = Vec::new();
    for r in list.runtimes.into_iter().filter(|r| r.is_available) {
        if r.platform != "iOS" && !r.name.starts_with("iOS") {
            continue;
        }
        runtimes.push(r.name);
        for t in r.supported {
            if matches!(t.family.as_str(), "iPhone" | "iPad") {
                types.push(t.name);
            }
        }
    }
    runtimes.sort();
    runtimes.dedup();
    types.sort();
    types.dedup();
    (runtimes, types)
}

async fn list_avds(sdk_root: Option<&Path>) -> Vec<String> {
    let Ok(sdk) = crate::android::sdk::Sdk::locate(sdk_root) else {
        return Vec::new();
    };
    match run(sdk.emulator(), ["-list-avds"], QUICK).await {
        Ok(out) => parse_avds(&out),
        Err(_) => Vec::new(),
    }
}

/// `emulator -list-avds` prints one name per line, sometimes after log lines.
pub fn parse_avds(out: &str) -> Vec<String> {
    let mut v: Vec<String> = out
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && l.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        })
        .map(str::to_string)
        .collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ios_runtimes_and_phone_and_tablet_types() {
        let json = r#"{"runtimes":[
          {"name":"iOS 27.2","platform":"iOS","isAvailable":true,"supportedDeviceTypes":[
            {"name":"iPhone 17","productFamily":"iPhone"},
            {"name":"iPad Air 11-inch (M4)","productFamily":"iPad"}]},
          {"name":"iOS 27.2","platform":"iOS","isAvailable":true,"supportedDeviceTypes":[
            {"name":"iPhone 17","productFamily":"iPhone"}]},
          {"name":"watchOS 13.0","platform":"watchOS","isAvailable":true,"supportedDeviceTypes":[
            {"name":"Apple Watch Ultra 4","productFamily":"Apple Watch"}]},
          {"name":"iOS 26.0","platform":"iOS","isAvailable":false,"supportedDeviceTypes":[]}
        ]}"#;
        let (r, t) = parse_runtimes(json);
        assert_eq!(r, vec!["iOS 27.2"]);
        assert_eq!(t, vec!["iPad Air 11-inch (M4)", "iPhone 17"]);
        assert_eq!(parse_runtimes("not json"), (vec![], vec![]));
    }

    #[test]
    fn reads_avds_and_memory() {
        let out = "INFO    | Storing crashdata in: /tmp/x\nhearth-pixel\nPixel_8_API_35\n\n";
        assert_eq!(parse_avds(out), vec!["Pixel_8_API_35", "hearth-pixel"]);
        assert_eq!(
            parse_meminfo_mb("MemTotal:       16384000 kB\nMemFree: 1 kB\n"),
            16000
        );
    }
}
