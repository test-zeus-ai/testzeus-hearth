use super::*;

const SAMPLE: &str = r#"
gateway_url = "https://hearth.example.com"
agent_token = "secret"
host = "mac-01"
agent_url = "http://10.0.0.5:4800"

[ios]
wda_derived_data = "/tmp/wda"

[[devices]]
pool = "pixel8"
platform = "android"
avd = "hearth-pixel8"

[[devices]]
pool = "iphone17"
platform = "ios"
device_type = "iPhone 17"
runtime = "iOS 27.2"
count = 2

[[devices]]
pool = "ipad"
platform = "ios"
device_type = "iPad Air 11-inch (M4)"
runtime = "iOS 27.2"
"#;

fn sample() -> Config {
    let cfg: Config = toml::from_str(SAMPLE).expect("sample parses");
    cfg.validate().expect("sample is valid");
    cfg
}

#[test]
fn parses_sample_with_defaults() {
    let cfg = sample();
    assert_eq!(cfg.listen, "0.0.0.0:4800");
    assert_eq!(cfg.heartbeat_secs, 3);
    assert_eq!(cfg.appium.bin, "appium");
    assert_eq!(cfg.android.snapshot, "hearth-clean");
    assert_eq!(
        cfg.ios.wda_derived_data.as_deref(),
        Some(Path::new("/tmp/wda"))
    );
    assert_eq!(cfg.devices.len(), 3);
    assert_eq!(cfg.token().expect("token"), "secret");
}

#[test]
fn plan_gives_ids_with_host_prefix_and_distinct_ports() {
    let plan = sample().plan();
    let ids: Vec<_> = plan.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "mac-01-pixel8-1",
            "mac-01-iphone17-1",
            "mac-01-iphone17-2",
            "mac-01-ipad-1"
        ]
    );
    assert!(ids.iter().all(|id| id.starts_with("mac-01-")));
    assert_eq!(plan[0].ports.appium, 4723);
    assert_eq!(plan[2].ports.appium, 4725);
    assert_eq!(plan[2].ports.wda, 8102);
    assert_eq!(plan[2].ports.mjpeg, 9102);
    assert_eq!(plan[1].ports.emulator_console, 5556);
}

#[test]
fn ipads_default_to_landscape() {
    let plan = sample().plan();
    assert_eq!(plan[1].group.orientation(), Orientation::Portrait);
    assert_eq!(plan[3].group.orientation(), Orientation::Landscape);
}

#[test]
fn rejects_missing_platform_fields() {
    let bad = SAMPLE.replace("avd = \"hearth-pixel8\"", "");
    let cfg: Config = toml::from_str(&bad).expect("parses");
    assert!(cfg.validate().is_err());
    let bad = SAMPLE.replace("runtime = \"iOS 27.2\"\ncount = 2", "count = 2");
    let cfg: Config = toml::from_str(&bad).expect("parses");
    assert!(cfg.validate().is_err());
}

#[test]
fn rejects_bad_host_and_unknown_keys() {
    let bad = SAMPLE.replace("host = \"mac-01\"", "host = \"mac 01\"");
    let cfg: Config = toml::from_str(&bad).expect("parses");
    assert!(cfg.validate().is_err());
    let bad = format!("unknown = 1\n{SAMPLE}");
    assert!(toml::from_str::<Config>(&bad).is_err());
}

#[test]
fn rejects_zero_count() {
    let bad = SAMPLE.replace("count = 2", "count = 0");
    let cfg: Config = toml::from_str(&bad).expect("parses");
    assert!(cfg.validate().is_err());
}
