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
    fn ignores_garbage() {
        let (json, headed) = merge(Some("not json"), Engine::Webkit, 1, 1);
        assert!(headed);
        assert_eq!(parse(&json), json!({"headless": false}));
    }
}
