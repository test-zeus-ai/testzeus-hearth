//! `xcrun simctl` calls.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use tokio::process::Child;

use crate::process::{run, spawn_logged};

const SHORT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Deserialize)]
pub struct SimDevice {
    pub udid: String,
    pub name: String,
    pub state: String,
}

#[derive(Debug, Deserialize)]
struct DeviceList {
    devices: std::collections::HashMap<String, Vec<SimDevice>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Runtime {
    pub identifier: String,
    pub name: String,
    pub version: String,
    #[serde(rename = "isAvailable", default)]
    pub is_available: bool,
}

#[derive(Debug, Deserialize)]
struct RuntimeList {
    runtimes: Vec<Runtime>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeviceType {
    pub identifier: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
struct DeviceTypeList {
    devicetypes: Vec<DeviceType>,
}

async fn simctl(args: &[&str], timeout: Duration) -> Result<String> {
    let mut all = vec!["simctl"];
    all.extend_from_slice(args);
    run("xcrun", all, timeout).await
}

pub async fn devices() -> Result<Vec<SimDevice>> {
    let out = simctl(&["list", "devices", "-j"], SHORT).await?;
    let list: DeviceList = serde_json::from_str(&out).context("parsing simctl devices")?;
    Ok(list.devices.into_values().flatten().collect())
}

pub async fn find_by_name(name: &str) -> Result<Vec<SimDevice>> {
    Ok(devices()
        .await?
        .into_iter()
        .filter(|d| d.name == name)
        .collect())
}

/// The runtime matching a name (`iOS 27.2`), version (`27.2`) or identifier.
pub async fn runtime(wanted: &str) -> Result<Runtime> {
    let out = simctl(&["list", "runtimes", "-j"], SHORT).await?;
    let list: RuntimeList = serde_json::from_str(&out).context("parsing simctl runtimes")?;
    pick_runtime(list.runtimes, wanted)
}

pub fn pick_runtime(runtimes: Vec<Runtime>, wanted: &str) -> Result<Runtime> {
    runtimes
        .into_iter()
        .filter(|r| r.is_available)
        .find(|r| r.identifier == wanted || r.name == wanted || r.version == wanted)
        .with_context(|| format!("no available simulator runtime `{wanted}`"))
}

/// The device type matching a name (`iPhone 17`) or identifier.
pub async fn device_type(wanted: &str) -> Result<DeviceType> {
    let out = simctl(&["list", "devicetypes", "-j"], SHORT).await?;
    let list: DeviceTypeList = serde_json::from_str(&out).context("parsing simctl device types")?;
    list.devicetypes
        .into_iter()
        .find(|t| t.identifier == wanted || t.name == wanted)
        .with_context(|| format!("no simulator device type `{wanted}`"))
}

pub async fn create(name: &str, device_type: &str, runtime: &str) -> Result<String> {
    let out = simctl(&["create", name, device_type, runtime], SHORT).await?;
    udid_from(&out)
}

/// APFS clone of a shut-down simulator.
pub async fn clone(source: &str, name: &str) -> Result<String> {
    let out = simctl(&["clone", source, name], Duration::from_secs(180)).await?;
    udid_from(&out)
}

fn udid_from(out: &str) -> Result<String> {
    let udid = out.trim();
    if udid.len() == 36 && udid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        Ok(udid.to_string())
    } else {
        bail!("simctl did not return a udid: {udid:?}")
    }
}

/// Boots and waits until the simulator has finished booting.
pub async fn boot(udid: &str, timeout: Duration) -> Result<()> {
    if let Err(e) = simctl(&["boot", udid], SHORT).await {
        // Booting a booted simulator is not an error for us.
        if !format!("{e:#}").contains("Booted") {
            return Err(e);
        }
    }
    simctl(&["bootstatus", udid, "-b"], timeout)
        .await
        .map(|_| ())
}

pub async fn shutdown(udid: &str) -> Result<()> {
    match simctl(&["shutdown", udid], Duration::from_secs(120)).await {
        Ok(_) => Ok(()),
        Err(e) if format!("{e:#}").contains("Shutdown") => Ok(()),
        Err(e) => Err(e),
    }
}

pub async fn delete(udid: &str) -> Result<()> {
    simctl(&["delete", udid], Duration::from_secs(120))
        .await
        .map(|_| ())
}

pub async fn install(udid: &str, app: &Path) -> Result<()> {
    let app = app.to_str().context("app path is not UTF-8")?;
    simctl(&["install", udid, app], Duration::from_secs(600))
        .await
        .map(|_| ())
}

pub fn record_video(udid: &str, out: &Path, log: &Path) -> Result<Child> {
    let out = out.to_str().context("video path is not UTF-8")?;
    spawn_logged(
        "xcrun",
        [
            "simctl",
            "io",
            udid,
            "recordVideo",
            "--codec=h264",
            "--force",
            out,
        ],
        log,
    )
}

/// The simulator's unified log for the last `secs` seconds.
pub async fn log_show(udid: &str, secs: u64, out: &Path) -> Result<()> {
    let last = format!("{}s", secs.max(1));
    let text = simctl(
        &[
            "spawn", udid, "log", "show", "--last", &last, "--style", "compact",
        ],
        Duration::from_secs(45),
    )
    .await?;
    tokio::fs::write(out, text).await?;
    Ok(())
}

/// `CFBundleIdentifier` from an app's Info.plist (binary or XML).
pub async fn bundle_id(app: &Path) -> Result<String> {
    let plist = app.join("Info.plist");
    let out = run(
        "plutil",
        [
            "-extract".as_ref(),
            "CFBundleIdentifier".as_ref(),
            "raw".as_ref(),
            "-o".as_ref(),
            "-".as_ref(),
            plist.as_os_str(),
        ],
        SHORT,
    )
    .await?;
    let id = out.trim().to_string();
    if id.is_empty() {
        bail!("{} has no CFBundleIdentifier", plist.display());
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt(id: &str, name: &str, version: &str, ok: bool) -> Runtime {
        Runtime {
            identifier: id.into(),
            name: name.into(),
            version: version.into(),
            is_available: ok,
        }
    }

    #[test]
    fn picks_runtime_by_name_version_or_id() {
        let all = || {
            vec![
                rt(
                    "com.apple.CoreSimulator.SimRuntime.iOS-26-0",
                    "iOS 26.0",
                    "26.0",
                    false,
                ),
                rt(
                    "com.apple.CoreSimulator.SimRuntime.iOS-27-2",
                    "iOS 27.2",
                    "27.2",
                    true,
                ),
            ]
        };
        assert_eq!(
            pick_runtime(all(), "iOS 27.2").expect("found").version,
            "27.2"
        );
        assert_eq!(pick_runtime(all(), "27.2").expect("found").name, "iOS 27.2");
        assert!(
            pick_runtime(all(), "iOS 26.0").is_err(),
            "unavailable runtimes are skipped"
        );
    }

    #[test]
    fn udid_validation() {
        assert!(udid_from("EA94D68F-9486-41C0-A9BA-73EC80C165CC\n").is_ok());
        assert!(udid_from("error").is_err());
    }

    #[test]
    fn parses_device_list() {
        let json = r#"{"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-27-2":[
            {"udid":"EA94D68F-9486-41C0-A9BA-73EC80C165CC","name":"iPhone 18 Pro","state":"Shutdown","isAvailable":true}
        ]}}"#;
        let list: DeviceList = serde_json::from_str(json).expect("parses");
        let all: Vec<SimDevice> = list.devices.into_values().flatten().collect();
        assert_eq!(all[0].name, "iPhone 18 Pro");
    }
}
