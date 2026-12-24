//! W3C WebDriver new-session requests: what the client asked for, and the errors the spec
//! defines. Selenium and Appium both speak this.

use serde_json::{Map, Value, json};

use crate::model::{Engine, UnknownVideo, Video};

/// The capabilities of a new-session body, flattened: `alwaysMatch` merged with the first
/// `firstMatch` entry (what every driver ends up using), or legacy `desiredCapabilities`.
pub fn merged_capabilities(body: &Value) -> Map<String, Value> {
    let caps = body.get("capabilities");
    let mut out = caps
        .and_then(|c| c.get("alwaysMatch"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(first) = caps
        .and_then(|c| c.get("firstMatch"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_object)
    {
        for (k, v) in first {
            out.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    if out.is_empty()
        && let Some(legacy) = body.get("desiredCapabilities").and_then(Value::as_object)
    {
        out = legacy.clone();
    }
    out
}

/// Rebuilds a new-session body from flattened capabilities.
pub fn new_session_body(caps: Map<String, Value>) -> Value {
    json!({ "capabilities": { "alwaysMatch": caps, "firstMatch": [{}] } })
}

/// Mobile platforms the farm can serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Android,
    Ios,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Android => "android",
            Platform::Ios => "ios",
        }
    }
}

/// What a new-session request is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Browser {
        engine: Engine,
        pool: Option<String>,
    },
    Device {
        platform: Platform,
        pool: Option<String>,
        os_version: Option<String>,
        device_name: Option<String>,
        app: Option<String>,
    },
}

/// Farm-specific options, under the `hearth:options` capability.
pub const HEARTH_OPTIONS: &str = "hearth:options";

fn hearth_option(caps: &Map<String, Value>, key: &str) -> Option<String> {
    caps.get(HEARTH_OPTIONS)?
        .get(key)?
        .as_str()
        .map(str::to_string)
}

fn cap_str(caps: &Map<String, Value>, key: &str) -> Option<String> {
    caps.get(key)
        .or_else(|| caps.get(&format!("appium:{key}")))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The session name from `hearth:options.name`, cleaned.
pub fn session_name(caps: &Map<String, Value>) -> Option<String> {
    crate::model::clean_session_name(&hearth_option(caps, "name")?)
}

/// Works out the target from the capabilities, or explains why it can't.
pub fn target(caps: &Map<String, Value>) -> Result<Target, String> {
    let pool = hearth_option(caps, "pool");
    let platform = cap_str(caps, "platformName").map(|p| p.to_ascii_lowercase());
    let mobile = match platform.as_deref() {
        Some("android") => Some(Platform::Android),
        Some("ios") => Some(Platform::Ios),
        _ => None,
    };
    if let Some(platform) = mobile {
        return Ok(Target::Device {
            platform,
            pool,
            os_version: cap_str(caps, "platformVersion"),
            device_name: cap_str(caps, "deviceName"),
            app: cap_str(caps, "app"),
        });
    }
    let browser = cap_str(caps, "browserName").unwrap_or_default();
    let engine = match browser.to_ascii_lowercase().as_str() {
        "chrome" | "chromium" => Engine::Chromium,
        "firefox" => Engine::Firefox,
        "" => {
            return Err(
                "set browserName (chrome or firefox), or platformName android or ios".into(),
            );
        }
        other => {
            return Err(format!(
                "this farm has no {other:?} browser; use chrome or firefox"
            ));
        }
    };
    Ok(Target::Browser { engine, pool })
}

/// Whether to record the session, from `hearth:options.video`. Only the words count: a JSON `false`
/// is refused like any other unknown value.
pub fn video_from_caps(caps: &Map<String, Value>) -> Result<Video, UnknownVideo> {
    match caps.get(HEARTH_OPTIONS).and_then(|o| o.get("video")) {
        None => Ok(Video::On),
        Some(Value::String(s)) => s.parse(),
        Some(other) => Err(UnknownVideo::new(&other.to_string())),
    }
}

/// A W3C error body: `{"value": {"error", "message", "stacktrace"}}`.
pub fn error_body(error: &str, message: &str) -> Value {
    json!({ "value": { "error": error, "message": message, "stacktrace": "" } })
}

/// Removes keys the farm owns or the driver would reject.
pub fn strip_farm_capabilities(caps: &mut Map<String, Value>) {
    caps.retain(|k, _| k != HEARTH_OPTIONS && !k.starts_with("se:"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_always_and_first_match() {
        let body = json!({"capabilities": {
            "alwaysMatch": {"browserName": "chrome"},
            "firstMatch": [{"browserName": "firefox", "acceptInsecureCerts": true}, {}]
        }});
        let caps = merged_capabilities(&body);
        assert_eq!(caps["browserName"], "chrome");
        assert_eq!(caps["acceptInsecureCerts"], true);
    }

    #[test]
    fn reads_legacy_desired_capabilities() {
        let body = json!({"desiredCapabilities": {"browserName": "firefox"}});
        assert_eq!(merged_capabilities(&body)["browserName"], "firefox");
    }

    #[test]
    fn finds_browser_targets() {
        let caps = merged_capabilities(&json!({"capabilities": {"alwaysMatch": {
            "browserName": "Chrome", "hearth:options": {"pool": "wd-chrome"}
        }}}));
        assert_eq!(
            target(&caps),
            Ok(Target::Browser {
                engine: Engine::Chromium,
                pool: Some("wd-chrome".into())
            })
        );
        let caps = merged_capabilities(
            &json!({"capabilities": {"alwaysMatch": {"browserName": "safari"}}}),
        );
        assert!(target(&caps).unwrap_err().contains("\"safari\""));
    }

    #[test]
    fn finds_device_targets_with_appium_prefixes() {
        let caps = merged_capabilities(&json!({"capabilities": {"alwaysMatch": {
            "platformName": "iOS",
            "appium:platformVersion": "27.2",
            "appium:deviceName": "iPad Air",
            "appium:app": "hearth:app:abc"
        }}}));
        assert_eq!(
            target(&caps),
            Ok(Target::Device {
                platform: Platform::Ios,
                pool: None,
                os_version: Some("27.2".into()),
                device_name: Some("iPad Air".into()),
                app: Some("hearth:app:abc".into()),
            })
        );
    }

    #[test]
    fn strips_farm_keys() {
        let mut caps = Map::new();
        caps.insert("hearth:options".into(), json!({}));
        caps.insert("se:cdpEnabled".into(), json!(true));
        caps.insert("browserName".into(), json!("chrome"));
        strip_farm_capabilities(&mut caps);
        assert_eq!(caps.len(), 1);
    }

    #[test]
    fn hearth_options_turn_the_recording_off() {
        let ask = |options: Value| {
            video_from_caps(json!({ "hearth:options": options }).as_object().unwrap())
        };
        assert_eq!(video_from_caps(&Map::new()), Ok(Video::On));
        assert_eq!(ask(json!({"name": "cart"})), Ok(Video::On));
        assert_eq!(ask(json!({"video": "off"})), Ok(Video::Off));
        assert!(ask(json!({"video": "no"})).is_err());
        assert!(ask(json!({"video": false})).is_err());
    }

    #[test]
    fn the_session_name_comes_from_hearth_options() {
        let caps = json!({"browserName": "chrome", "hearth:options": {"name": " cart total "}});
        assert_eq!(
            session_name(caps.as_object().unwrap()),
            Some("cart total".into())
        );
        let none = json!({"browserName": "chrome", "hearth:options": {"name": 5}});
        assert_eq!(session_name(none.as_object().unwrap()), None);
    }
}
