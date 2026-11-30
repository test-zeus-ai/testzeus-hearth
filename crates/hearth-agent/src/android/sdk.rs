//! Finding the Android SDK tools and AVDs, and reading APK metadata.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::process::run;

#[derive(Debug, Clone)]
pub struct Sdk {
    pub root: PathBuf,
}

impl Sdk {
    /// The SDK from the config, `ANDROID_HOME`, `ANDROID_SDK_ROOT` or the usual install places.
    pub fn locate(configured: Option<&Path>) -> Result<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let candidates = [
            configured.map(Path::to_path_buf),
            std::env::var_os("ANDROID_HOME").map(PathBuf::from),
            std::env::var_os("ANDROID_SDK_ROOT").map(PathBuf::from),
            home.as_ref().map(|h| h.join("Library/Android/sdk")),
            home.as_ref().map(|h| h.join("Android/Sdk")),
        ];
        candidates
            .into_iter()
            .flatten()
            .map(|p| expand_home(&p))
            .find(|p| p.join("platform-tools").is_dir())
            .map(|root| Self { root })
            .context("no Android SDK found; set [android] sdk_root or ANDROID_HOME")
    }

    pub fn adb(&self) -> PathBuf {
        self.root.join("platform-tools/adb")
    }

    pub fn emulator(&self) -> PathBuf {
        self.root.join("emulator/emulator")
    }

    /// `aapt2` from the newest build-tools.
    pub fn aapt2(&self) -> Result<PathBuf> {
        let dir = self.root.join("build-tools");
        let mut versions: Vec<PathBuf> = std::fs::read_dir(&dir)
            .with_context(|| format!("reading {}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path().join("aapt2")))
            .filter(|p| p.is_file())
            .collect();
        versions.sort();
        versions.pop().context("no aapt2 in the SDK build-tools")
    }

    /// Package and launchable activity of an APK.
    pub async fn badging(&self, apk: &Path) -> Result<(String, Option<String>)> {
        let aapt2 = self.aapt2()?;
        let out = run(
            &aapt2,
            [
                std::ffi::OsStr::new("dump"),
                "badging".as_ref(),
                apk.as_os_str(),
            ],
            Duration::from_secs(60),
        )
        .await?;
        parse_badging(&out)
    }
}

/// The folder of an AVD, from `$ANDROID_AVD_HOME` or `~/.android/avd`.
pub fn avd_dir(avd: &str) -> Result<PathBuf> {
    let home = match std::env::var_os("ANDROID_AVD_HOME") {
        Some(h) => PathBuf::from(h),
        None => {
            PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".android/avd")
        }
    };
    let ini = home.join(format!("{avd}.ini"));
    if let Ok(text) = std::fs::read_to_string(&ini)
        && let Some(path) = text.lines().find_map(|l| l.strip_prefix("path="))
    {
        return Ok(PathBuf::from(path.trim()));
    }
    let dir = home.join(format!("{avd}.avd"));
    if dir.is_dir() {
        Ok(dir)
    } else {
        bail!("AVD `{avd}` not found in {}", home.display())
    }
}

/// Reads `package: name='…'` and `launchable-activity: name='…'` from `aapt2 dump badging`.
pub fn parse_badging(out: &str) -> Result<(String, Option<String>)> {
    let field = |prefix: &str| {
        out.lines()
            .find(|l| l.starts_with(prefix))
            .and_then(|l| quoted_after(l, "name='"))
    };
    let package = field("package:").context("aapt2 shows no package name")?;
    Ok((package, field("launchable-activity:")))
}

fn quoted_after(line: &str, key: &str) -> Option<String> {
    let start = line.find(key)? + key.len();
    let end = line[start..].find('\'')?;
    Some(line[start..start + end].to_string())
}

fn expand_home(p: &Path) -> PathBuf {
    match (p.strip_prefix("~"), std::env::var_os("HOME")) {
        (Ok(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => p.to_path_buf(),
    }
}

/// `adb emu avd snapshot list` output contains the snapshot name as a column.
pub fn snapshot_listed(list: &str, name: &str) -> bool {
    list.lines()
        .any(|l| l.split_whitespace().any(|w| w == name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BADGING: &str = "package: name='io.appium.settings' versionCode='70' versionName='5.14.6' platformBuildVersionName='15'\n\
sdkVersion:'21'\n\
launchable-activity: name='io.appium.settings.Settings'  label='Appium Settings' icon=''\n";

    #[test]
    fn parses_badging() {
        let (pkg, act) = parse_badging(BADGING).expect("parses");
        assert_eq!(pkg, "io.appium.settings");
        assert_eq!(act.as_deref(), Some("io.appium.settings.Settings"));
    }

    #[test]
    fn badging_without_activity() {
        let (pkg, act) = parse_badging("package: name='a.b' versionCode='1'\n").expect("parses");
        assert_eq!(pkg, "a.b");
        assert_eq!(act, None);
        assert!(parse_badging("nothing").is_err());
    }

    #[test]
    fn snapshot_list_matching() {
        let list = "List of snapshots present on all disks:\nID        TAG               VM SIZE                DATE       VM CLOCK\n--        hearth-clean      1.2G  2026-11-30 10:00:00   00:01:00.000\nOK\n";
        assert!(snapshot_listed(list, "hearth-clean"));
        assert!(!snapshot_listed(list, "hearth"));
    }
}
