//! W3C WebDriver and Appium commands on the farm's `/wd/hub`.

use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::client::{FarmClient, FarmError, FarmResult, NEW_SESSION_TIMEOUT};
use crate::params::{Engine, Platform};

/// The W3C key of an element reference.
const ELEMENT_KEY: &str = "element-6066-11e4-a52e-4f735466cecf";

/// The farm-only options: a pool by name.
fn hearth_options(caps: &mut Map<String, Value>, pool: Option<&str>) {
    if let Some(pool) = pool.map(str::trim).filter(|p| !p.is_empty()) {
        caps.insert("hearth:options".into(), json!({ "pool": pool }));
    }
}

/// Capabilities for a browser session.
pub fn browser_caps(engine: Engine, pool: Option<&str>) -> Value {
    let mut caps = Map::new();
    caps.insert("browserName".into(), json!(engine.browser_name()));
    hearth_options(&mut caps, pool);
    Value::Object(caps)
}

/// Capabilities for a device session.
pub fn device_caps(platform: Platform, pool: Option<&str>, app: Option<&str>) -> Value {
    let mut caps = Map::new();
    caps.insert("platformName".into(), json!(platform.platform_name()));
    caps.insert(
        "appium:automationName".into(),
        json!(platform.automation_name()),
    );
    if let Some(app) = app {
        caps.insert("appium:app".into(), json!(app));
    }
    hearth_options(&mut caps, pool);
    Value::Object(caps)
}

/// A one-finger tap at a point, as W3C pointer actions.
pub fn tap_actions(x: f64, y: f64) -> Value {
    json!({"actions": [{
        "type": "pointer", "id": "finger", "parameters": {"pointerType": "touch"},
        "actions": [
            {"type": "pointerMove", "duration": 0, "x": x.round(), "y": y.round()},
            {"type": "pointerDown", "button": 0},
            {"type": "pause", "duration": 80},
            {"type": "pointerUp", "button": 0}
        ]
    }]})
}

/// Typing text into whatever has focus, as W3C key actions.
pub fn key_actions(text: &str) -> Value {
    let keys: Vec<Value> = text
        .chars()
        .flat_map(|c| {
            let k = c.to_string();
            [
                json!({"type": "keyDown", "value": k}),
                json!({"type": "keyUp", "value": k}),
            ]
        })
        .collect();
    json!({"actions": [{"type": "key", "id": "keyboard", "actions": keys}]})
}

/// Reads the session id from a new-session answer's `value`.
pub fn session_id(value: &Value) -> FarmResult<String> {
    value
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| FarmError::Invalid("the farm's new-session answer had no sessionId".into()))
}

/// Reads an element reference from a find-element answer's `value`.
pub fn element_id(value: &Value) -> FarmResult<String> {
    value
        .get(ELEMENT_KEY)
        .or_else(|| value.get("ELEMENT"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| FarmError::Invalid("the find-element answer had no element".into()))
}

/// Opens a session; answers its id.
pub async fn open(farm: &FarmClient, caps: Value) -> FarmResult<String> {
    let body = json!({"capabilities": {"alwaysMatch": caps, "firstMatch": [{}]}});
    let value = farm
        .webdriver(Method::POST, "/session", Some(body), NEW_SESSION_TIMEOUT)
        .await?;
    session_id(&value)
}

/// One command on a session: `path` is relative to `/session/{id}`.
pub async fn command(
    farm: &FarmClient,
    id: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> FarmResult<Value> {
    farm.wd(method, &format!("/session/{id}{path}"), body).await
}

/// Ends a session.
pub async fn close(farm: &FarmClient, id: &str) -> FarmResult<()> {
    command(farm, id, Method::DELETE, "", None)
        .await
        .map(|_| ())
}

/// Finds the first element matching a CSS selector.
pub async fn find_css(farm: &FarmClient, id: &str, selector: &str) -> FarmResult<String> {
    let body = json!({"using": "css selector", "value": selector});
    let value = command(farm, id, Method::POST, "/element", Some(body)).await?;
    element_id(&value)
}

/// A PNG screenshot of the session (or of one element), base64-encoded.
pub async fn screenshot(farm: &FarmClient, id: &str, element: Option<&str>) -> FarmResult<String> {
    let path = match element {
        Some(e) => format!("/element/{e}/screenshot"),
        None => "/screenshot".into(),
    };
    let value = command(farm, id, Method::GET, &path, None).await?;
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| FarmError::Invalid("the screenshot answer was not an image".into()))
}

/// The page's title and URL, for answers after navigation.
pub async fn page_summary(farm: &FarmClient, id: &str) -> FarmResult<Value> {
    let title = command(farm, id, Method::GET, "/title", None).await?;
    let url = command(farm, id, Method::GET, "/url", None).await?;
    Ok(json!({"title": title, "url": url}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_caps_name_the_engine_and_pool() {
        let caps = browser_caps(Engine::Firefox, Some("selenium-firefox"));
        assert_eq!(caps["browserName"], "firefox");
        assert_eq!(caps["hearth:options"]["pool"], "selenium-firefox");
        assert!(
            browser_caps(Engine::Chrome, Some(" "))
                .get("hearth:options")
                .is_none()
        );
    }

    #[test]
    fn device_caps_carry_the_app() {
        let caps = device_caps(Platform::Ios, None, Some("hearth:app:abc"));
        assert_eq!(caps["platformName"], "iOS");
        assert_eq!(caps["appium:automationName"], "XCUITest");
        assert_eq!(caps["appium:app"], "hearth:app:abc");
        let android = device_caps(Platform::Android, Some("pixel"), None);
        assert_eq!(android["appium:automationName"], "UiAutomator2");
        assert!(android.get("appium:app").is_none());
    }

    #[test]
    fn a_tap_is_move_down_pause_up() {
        let a = tap_actions(10.4, 20.6);
        let steps = a["actions"][0]["actions"].as_array().expect("steps");
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[0]["x"], 10.0);
        assert_eq!(steps[0]["y"], 21.0);
        assert_eq!(a["actions"][0]["parameters"]["pointerType"], "touch");
    }

    #[test]
    fn text_becomes_key_down_and_up() {
        let a = key_actions("hé");
        let steps = a["actions"][0]["actions"].as_array().expect("steps");
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[2]["value"], "é");
    }

    #[test]
    fn reads_element_and_session_ids() {
        assert_eq!(element_id(&json!({ELEMENT_KEY: "e1"})).expect("w3c"), "e1");
        assert_eq!(element_id(&json!({"ELEMENT": "e2"})).expect("legacy"), "e2");
        assert!(element_id(&json!({})).is_err());
        assert_eq!(session_id(&json!({"sessionId": "s1"})).expect("id"), "s1");
    }
}
