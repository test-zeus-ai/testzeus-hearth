//! Launch options the node gives Playwright's server for a session.

use hearth_core::model::Engine;
use serde_json::{Map, Value, json};

/// Merges the client's `x-playwright-launch-options` with what the farm needs: a headed browser on
/// the virtual screen (so it can be recorded and watched), sized to the screen. A client that asks
/// for `headless: true` gets it, without video.
///
/// Returns the JSON to send and whether the browser is headed.
pub fn merge(client: Option<&str>, engine: Engine, width: u32, height: u32) -> (String, bool) {
    let mut opts: Map<String, Value> = client
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    // Only options that shape the browser; nothing that picks a binary, sets its environment or
    // writes outside the session.
    opts.retain(|k, _| ALLOWED_OPTIONS.contains(&k.as_str()));
    if let Some(Value::Array(args)) = opts.get_mut("args") {
        args.retain(|a| a.as_str().is_some_and(safe_arg));
    }
    let headed = opts.get("headless").and_then(Value::as_bool) != Some(true);
    opts.insert("headless".into(), Value::Bool(!headed));
    if headed && engine == Engine::Chromium {
        let mut args: Vec<Value> = opts
            .get("args")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        args.retain(|a| {
            let s = a.as_str().unwrap_or_default();
            !s.starts_with("--window-size") && !s.starts_with("--window-position")
        });
        args.push(json!(format!("--window-size={width},{height}")));
        args.push(json!("--window-position=0,0"));
        opts.insert("args".into(), Value::Array(args));
    }
    (Value::Object(opts).to_string(), headed)
}

/// Launch options a client may set.
const ALLOWED_OPTIONS: [&str; 8] = [
    "headless",
    "args",
    "slowMo",
    "timeout",
    "proxy",
    "ignoreDefaultArgs",
    "firefoxUserPrefs",
    "chromiumSandbox",
];

/// Browser flags that would run another program or open the browser to others.
pub fn safe_arg(arg: &str) -> bool {
    const DANGEROUS: [&str; 9] = [
        "--renderer-cmd-prefix",
        "--gpu-launcher",
        "--utility-cmd-prefix",
        "--browser-subprocess-path",
        "--remote-debugging",
        "--remote-allow-origins",
        "--user-data-dir",
        "--ppapi-plugin-launcher",
        "--plugin-launcher",
    ];
    let lower = arg.to_ascii_lowercase();
    !DANGEROUS.iter().any(|d| lower.starts_with(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn defaults_to_headed_and_screen_sized() {
        let (json, headed) = merge(None, Engine::Chromium, 1280, 720);
        assert!(headed);
        let v = parse(&json);
        assert_eq!(v["headless"], false);
        assert_eq!(
            v["args"],
            json!(["--window-size=1280,720", "--window-position=0,0"])
        );
    }

    #[test]
    fn keeps_client_options_and_honours_headless() {
        let (json, headed) = merge(
            Some(r#"{"headless":true,"slowMo":50}"#),
            Engine::Firefox,
            1,
            1,
        );
        assert!(!headed);
        let v = parse(&json);
        assert_eq!(v["slowMo"], 50);
        assert!(v.get("args").is_none());
    }

    #[test]
    fn replaces_client_window_size() {
        let (json, _) = merge(
            Some(r#"{"args":["--lang=fr","--window-size=10,10"]}"#),
            Engine::Chromium,
            800,
            600,
        );
        let v = parse(&json);
        assert_eq!(
            v["args"],
            json!([
                "--lang=fr",
                "--window-size=800,600",
                "--window-position=0,0"
            ])
        );
    }

    #[test]
    fn drops_options_that_pick_binaries_or_environment() {
        let (json, _) = merge(
            Some(
                r#"{"executablePath":"/bin/sh","env":{"X":"1"},"tracesDir":"/","args":["--renderer-cmd-prefix=sh -c id","--lang=de"]}"#,
            ),
            Engine::Chromium,
            10,
            10,
        );
        let v = parse(&json);
        assert!(
            v.get("executablePath").is_none()
                && v.get("env").is_none()
                && v.get("tracesDir").is_none()
        );
        assert_eq!(v["args"][0], "--lang=de");
    }

    #[test]
    fn ignores_garbage() {
        let (json, headed) = merge(Some("not json"), Engine::Webkit, 1, 1);
        assert!(headed);
        assert_eq!(parse(&json), json!({"headless": false}));
    }
}
