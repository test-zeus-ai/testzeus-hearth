//! Device plan lines as people type them, turned into the plan lines the farm's API takes.
//!
//! | Typed | Meaning |
//! | --- | --- |
//! | `iPhone 17@iOS 27.2=3` | three iPhone 17 simulators on iOS 27.2 (`ios:` in front is optional) |
//! | `iPad Air 11-inch (M4)@27.2` | one iPad (a bare version means `iOS 27.2`; no count means 1) |
//! | `android:Pixel_8_API_35=2` | two emulators of the AVD `Pixel_8_API_35` |
//! | `pool:iphone-17-ios-27-2=4` | four devices of a pool the farm already has |
//! | `... as my-pool` | name the pool made for these devices (otherwise the farm names it) |

use anyhow::{Result, bail};
use serde::Serialize;

/// One line of a host's device plan, as `PUT /api/hosts/{name}/plan` takes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanLine {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avd: Option<String>,
    pub count: u16,
}

const EXAMPLES: &str = "write \"iPhone 17@iOS 27.2=3\", android:Pixel_8_API_35=2 or pool:<pool>=N \
                        (`hearth hosts devices <host>` lists what a Mac can run)";

/// Host and pool names: 1 to 48 lowercase letters, digits and dashes.
pub fn valid_name(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Parses one typed plan line.
pub fn parse(spec: &str) -> Result<PlanLine> {
    let spec = spec.trim();
    if spec.is_empty() {
        bail!("empty device line: {EXAMPLES}");
    }
    let (spec, pool_name) = match spec.rsplit_once(" as ") {
        Some((rest, name)) => {
            let name = name.trim();
            if !valid_name(name) {
                bail!("{name:?} cannot be a pool name: use lowercase letters, digits and '-'");
            }
            (rest.trim(), Some(name.to_string()))
        }
        None => (spec, None),
    };
    let (what, count) = split_count(spec)?;
    let line = |platform: &str| PlanLine {
        pool: pool_name.clone(),
        platform: Some(platform.to_string()),
        device_type: None,
        runtime: None,
        avd: None,
        count,
    };
    if let Some(pool) = strip_prefix_ci(what, "pool:") {
        let pool = pool.trim();
        if pool_name.is_some() {
            bail!("`as <name>` names a new pool; pool:{pool} already has one");
        }
        if !valid_name(pool) {
            bail!("{pool:?} is not a pool name: use lowercase letters, digits and '-'");
        }
        return Ok(PlanLine {
            pool: Some(pool.to_string()),
            platform: None,
            ..line("")
        });
    }
    if let Some(avd) = strip_prefix_ci(what, "android:") {
        let avd = avd.trim();
        if avd.is_empty() || avd.contains(char::is_whitespace) {
            bail!("{avd:?} is not an AVD name (`emulator -list-avds` shows them; no spaces)");
        }
        return Ok(PlanLine {
            avd: Some(avd.to_string()),
            ..line("android")
        });
    }
    let what = strip_prefix_ci(what, "ios:").unwrap_or(what);
    let Some((device_type, runtime)) = what.rsplit_once('@') else {
        bail!("{spec:?} is not a device line: {EXAMPLES}");
    };
    let device_type = device_type.trim();
    let runtime = runtime_name(runtime.trim());
    if device_type.is_empty() || runtime.is_empty() {
        bail!("{spec:?} needs a device type and an iOS runtime, like \"iPhone 17@iOS 27.2\"");
    }
    Ok(PlanLine {
        device_type: Some(device_type.to_string()),
        runtime: Some(runtime),
        ..line("ios")
    })
}

/// Parses every line; the first bad one is the error.
pub fn parse_all(specs: &[String]) -> Result<Vec<PlanLine>> {
    specs.iter().map(|s| parse(s)).collect()
}

/// `what=N`, or `what` alone for one device.
fn split_count(spec: &str) -> Result<(&str, u16)> {
    let Some((what, n)) = spec.rsplit_once('=') else {
        return Ok((spec, 1));
    };
    let n = n.trim();
    match n.parse::<u16>() {
        Ok(0) => bail!("{spec:?}: the count must be 1 or more (leave the line out to remove it)"),
        Ok(count) if count <= 100 => Ok((what.trim(), count)),
        Ok(_) => bail!("{spec:?}: more than 100 devices on one host is not a plan"),
        Err(_) => bail!("{spec:?}: {n:?} is not a number of devices"),
    }
}

/// `27.2` means `iOS 27.2`; `ios 27.2` is written as simctl writes it.
fn runtime_name(runtime: &str) -> String {
    if runtime.starts_with(|c: char| c.is_ascii_digit()) {
        return format!("iOS {runtime}");
    }
    match strip_prefix_ci(runtime, "ios ") {
        Some(v) => format!("iOS {}", v.trim()),
        None => runtime.to_string(),
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ios(device: &str, runtime: &str, count: u16) -> PlanLine {
        PlanLine {
            pool: None,
            platform: Some("ios".into()),
            device_type: Some(device.into()),
            runtime: Some(runtime.into()),
            avd: None,
            count,
        }
    }

    #[test]
    fn parses_ios_lines() {
        assert_eq!(
            parse("iPhone 17@iOS 27.2=3").unwrap(),
            ios("iPhone 17", "iOS 27.2", 3)
        );
        assert_eq!(
            parse("iPad Air 11-inch (M4)@iOS 27.2=1").unwrap(),
            ios("iPad Air 11-inch (M4)", "iOS 27.2", 1)
        );
        assert_eq!(
            parse(" ios:iPhone 17 @ 27.2 ").unwrap(),
            ios("iPhone 17", "iOS 27.2", 1)
        );
        assert_eq!(
            parse("iPhone 17@ios 27.2 = 2").unwrap(),
            ios("iPhone 17", "iOS 27.2", 2)
        );
    }

    #[test]
    fn parses_android_and_pool_lines() {
        let a = parse("android:Pixel_8_API_35=2").unwrap();
        assert_eq!(a.platform.as_deref(), Some("android"));
        assert_eq!(a.avd.as_deref(), Some("Pixel_8_API_35"));
        assert_eq!(a.count, 2);
        let p = parse("pool:iphone-17-ios-27-2=4").unwrap();
        assert_eq!(p.pool.as_deref(), Some("iphone-17-ios-27-2"));
        assert_eq!(p.platform, None);
        assert_eq!(p.count, 4);
    }

    #[test]
    fn names_the_pool_with_as() {
        let l = parse("iPhone 17@iOS 27.2=2 as iphones").unwrap();
        assert_eq!(l.pool.as_deref(), Some("iphones"));
        assert_eq!(l.count, 2);
        assert!(parse("iPhone 17@iOS 27.2 as Bad Name").is_err());
        assert!(parse("pool:a=1 as b").is_err());
    }

    #[test]
    fn serializes_as_the_api_expects() {
        let v = serde_json::to_value(parse("iPhone 17@iOS 27.2=3").unwrap()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"platform": "ios", "deviceType": "iPhone 17",
                               "runtime": "iOS 27.2", "count": 3})
        );
        let v = serde_json::to_value(parse("pool:p=1").unwrap()).unwrap();
        assert_eq!(v, serde_json::json!({"pool": "p", "count": 1}));
    }

    #[test]
    fn bad_lines_explain_themselves() {
        for (spec, want) in [
            ("", "empty"),
            ("iPhone 17", "not a device line"),
            ("@iOS 27.2", "needs a device type"),
            ("iPhone 17@iOS 27.2=0", "1 or more"),
            ("iPhone 17@iOS 27.2=x", "not a number"),
            ("iPhone 17@iOS 27.2=500", "more than 100"),
            ("android:", "not an AVD"),
            ("android:Pixel 8", "not an AVD"),
            ("pool:Bad_Pool=1", "not a pool name"),
        ] {
            let e = parse(spec).unwrap_err().to_string();
            assert!(e.contains(want), "{spec:?}: {e}");
        }
    }

    #[test]
    fn parse_all_stops_at_the_first_bad_line() {
        let ok = parse_all(&["iPhone 17@27.2=2".into(), "android:P=1".into()]).unwrap();
        assert_eq!(ok.len(), 2);
        assert!(parse_all(&["iPhone 17@27.2".into(), "nope".into()]).is_err());
    }

    #[test]
    fn names_follow_the_farm_rules() {
        assert!(valid_name("mac-mini-3"));
        assert!(!valid_name(""));
        assert!(!valid_name("Mac"));
        assert!(!valid_name(&"a".repeat(49)));
    }
}
