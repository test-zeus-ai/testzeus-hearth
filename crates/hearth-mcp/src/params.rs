//! Tool arguments. Each struct's JSON schema is what agents see in `tools/list`.

use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use serde_json::Value;

/// A browser engine served over WebDriver.
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Chrome,
    Firefox,
}

impl Engine {
    pub fn browser_name(self) -> &'static str {
        match self {
            Engine::Chrome => "chrome",
            Engine::Firefox => "firefox",
        }
    }
}

/// A device platform served over Appium.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Ios,
}

impl Platform {
    pub fn platform_name(self) -> &'static str {
        match self {
            Platform::Android => "Android",
            Platform::Ios => "iOS",
        }
    }

    pub fn automation_name(self) -> &'static str {
        match self {
            Platform::Android => "UiAutomator2",
            Platform::Ios => "XCUITest",
        }
    }
}

/// A session state, as the farm records it.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Queued,
    Running,
    Finishing,
    Done,
    Failed,
}

impl SessionState {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionState::Queued => "queued",
            SessionState::Running => "running",
            SessionState::Finishing => "finishing",
            SessionState::Done => "done",
            SessionState::Failed => "failed",
        }
    }
}

/// How a test suite connects.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Framework {
    Playwright,
    Selenium,
    Appium,
}

/// The test suite's language.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// JavaScript or TypeScript.
    Js,
    Python,
    Java,
    Dotnet,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListSessionsArgs {
    /// Only sessions in this state.
    pub state: Option<SessionState>,
    /// How many sessions, newest first (1 to 500, default 20).
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SessionArgs {
    /// The farm's session id.
    pub session_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ConnectionArgs {
    /// The test framework.
    pub framework: Framework,
    /// The test suite's language. Default: js for Playwright and Selenium, python for Appium.
    pub language: Option<Language>,
    /// Playwright: chromium, firefox or webkit. Selenium: chrome or firefox. Appium: android or ios.
    pub engine: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UploadArgs {
    /// Path of a local Android `.apk` or an iOS simulator `.app` packed as `.zip`/`.app.zip`.
    pub path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BrowserOpenArgs {
    /// chrome (default) or firefox.
    #[serde(default)]
    pub engine: Engine,
    /// A URL to open once the browser is up.
    pub url: Option<String>,
    /// A WebDriver pool by name (see farm_status). Default: the farm's pool for the engine.
    pub pool: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NavigateArgs {
    /// The URL to open.
    pub url: String,
    /// The browser session. Default: the latest one opened with browser_open.
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ClickArgs {
    /// CSS selector of the element; the first match is clicked.
    pub selector: String,
    /// The browser session. Default: the latest one opened with browser_open.
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TypeArgs {
    /// CSS selector of the input; the first match gets the text.
    pub selector: String,
    /// The text to type.
    pub text: String,
    /// Clear the field first.
    #[serde(default)]
    pub clear: bool,
    /// Press Enter after typing (submits most forms).
    #[serde(default)]
    pub press_enter: bool,
    /// The browser session. Default: the latest one opened with browser_open.
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ElementArgs {
    /// CSS selector of one element. Default: the whole page.
    pub selector: Option<String>,
    /// The browser session. Default: the latest one opened with browser_open.
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EvalArgs {
    /// JavaScript function body run in the page; use `return` to send a value back, and
    /// `arguments[0]`... for `args`.
    pub script: String,
    /// Arguments passed to the script.
    #[serde(default)]
    pub args: Vec<Value>,
    /// The browser session. Default: the latest one opened with browser_open.
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct OptionalSessionArgs {
    /// The session. Default: the latest one this server opened of that kind.
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeviceOpenArgs {
    /// android or ios.
    pub platform: Platform,
    /// A device pool by name (see farm_status). Default: the best pool for the platform.
    pub pool: Option<String>,
    /// An uploaded app, `hearth:app:<sha256>` (from upload_app). Default: the home screen.
    pub app: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TapArgs {
    /// X in device points (the screenshot's pixels divided by the screen scale).
    pub x: f64,
    /// Y in device points.
    pub y: f64,
    /// The device session. Default: the latest one opened with device_open.
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeviceTypeArgs {
    /// Text typed into the focused field (tap the field first).
    pub text: String,
    /// The device session. Default: the latest one opened with device_open.
    pub session_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse<T: for<'de> Deserialize<'de>>(v: Value) -> Result<T, serde_json::Error> {
        serde_json::from_value(v)
    }

    #[test]
    fn browser_open_defaults_to_chrome() {
        let a: BrowserOpenArgs = parse(json!({})).expect("args");
        assert_eq!(a.engine, Engine::Chrome);
        let a: BrowserOpenArgs = parse(json!({"engine": "firefox", "url": "x"})).expect("args");
        assert_eq!(a.engine, Engine::Firefox);
    }

    #[test]
    fn unknown_enums_are_refused() {
        assert!(parse::<BrowserOpenArgs>(json!({"engine": "safari"})).is_err());
        assert!(parse::<DeviceOpenArgs>(json!({"platform": "windows"})).is_err());
        assert!(parse::<ListSessionsArgs>(json!({"state": "paused"})).is_err());
    }

    #[test]
    fn required_fields_are_required() {
        assert!(parse::<ClickArgs>(json!({})).is_err());
        assert!(parse::<TapArgs>(json!({"x": 1})).is_err());
        let t: TypeArgs = parse(json!({"selector": "#q", "text": "hi"})).expect("args");
        assert!(!t.clear && !t.press_enter && t.session_id.is_none());
    }

    #[test]
    fn schemas_list_enum_values_and_required_fields() {
        let schema = serde_json::to_value(schemars::schema_for!(DeviceOpenArgs)).expect("schema");
        let text = schema.to_string();
        assert!(text.contains("\"android\"") && text.contains("\"ios\""));
        assert_eq!(schema["required"], json!(["platform"]));
        let schema = serde_json::to_value(schemars::schema_for!(TapArgs)).expect("schema");
        assert_eq!(schema["required"], json!(["x", "y"]));
    }
}
