//! Take control of a device from the UI: taps, swipes, text, buttons and rotation, sent as
//! Appium W3C actions on the running session.

use std::time::Duration;

use axum::extract::FromRequest;
use axum::extract::Request;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::{IntoResponse, Response};
use hearth_core::model::SessionState;
use hearth_core::store::{SessionRecord, Store};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::error::ApiError;

/// How often an open control socket looks whether its session is over.
const ENDED_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum DeviceInput {
    Tap {
        x: f64,
        y: f64,
    },
    Swipe {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        #[serde(default)]
        ms: Option<u64>,
    },
    Text {
        text: String,
    },
    Button {
        name: String,
    },
    Key {
        key: String,
    },
    Rotate {
        to: String,
    },
}

/// The Appium call for one input: method-less POST path under the session, and its body.
/// `w`/`h` are the device window size in points.
pub fn appium_call(input: &DeviceInput, platform: &str, w: f64, h: f64) -> Option<(String, Value)> {
    let pt = |fx: f64, fy: f64| {
        (
            (fx.clamp(0.0, 1.0) * w).round(),
            (fy.clamp(0.0, 1.0) * h).round(),
        )
    };
    let pointer = |actions: Vec<Value>| json!({"actions": [{"type": "pointer", "id": "finger", "parameters": {"pointerType": "touch"}, "actions": actions}]});
    match input {
        DeviceInput::Tap { x, y } => {
            let (px, py) = pt(*x, *y);
            Some((
                "actions".into(),
                pointer(vec![
                    json!({"type": "pointerMove", "duration": 0, "x": px, "y": py}),
                    json!({"type": "pointerDown", "button": 0}),
                    json!({"type": "pause", "duration": 60}),
                    json!({"type": "pointerUp", "button": 0}),
                ]),
            ))
        }
        DeviceInput::Swipe { x1, y1, x2, y2, ms } => {
            let (ax, ay) = pt(*x1, *y1);
            let (bx, by) = pt(*x2, *y2);
            Some((
                "actions".into(),
                pointer(vec![
                    json!({"type": "pointerMove", "duration": 0, "x": ax, "y": ay}),
                    json!({"type": "pointerDown", "button": 0}),
                    json!({"type": "pointerMove", "duration": ms.unwrap_or(300).clamp(50, 3000), "x": bx, "y": by}),
                    json!({"type": "pointerUp", "button": 0}),
                ]),
            ))
        }
        DeviceInput::Text { text } if !text.is_empty() => {
            let keys: Vec<Value> = text
                .chars()
                .flat_map(|c| {
                    [
                        json!({"type": "keyDown", "value": c.to_string()}),
                        json!({"type": "keyUp", "value": c.to_string()}),
                    ]
                })
                .collect();
            Some((
                "actions".into(),
                json!({"actions": [{"type": "key", "id": "keyboard", "actions": keys}]}),
            ))
        }
        DeviceInput::Text { .. } => None,
        DeviceInput::Button { name } => match (platform, name.as_str()) {
            ("android", "home") => Some((
                "execute/sync".into(),
                json!({"script": "mobile: pressKey", "args": [{"keycode": 3}]}),
            )),
            ("android", "back") => Some((
                "execute/sync".into(),
                json!({"script": "mobile: pressKey", "args": [{"keycode": 4}]}),
            )),
            ("ios", "home") => Some((
                "execute/sync".into(),
                json!({"script": "mobile: pressButton", "args": [{"name": "home"}]}),
            )),
            _ => None,
        },
        DeviceInput::Key { key } => {
            let code = webdriver_key(key)?;
            Some((
                "actions".into(),
                json!({"actions": [{"type": "key", "id": "keyboard", "actions": [
                    {"type": "keyDown", "value": code},
                    {"type": "keyUp", "value": code},
                ]}]}),
            ))
        }
        DeviceInput::Rotate { to } => {
            let o = if to == "landscape" {
                "LANDSCAPE"
            } else {
                "PORTRAIT"
            };
            Some(("orientation".into(), json!({"orientation": o})))
        }
    }
}

/// The WebDriver code point for a DOM key name.
fn webdriver_key(key: &str) -> Option<String> {
    let code = match key {
        "Backspace" => '\u{E003}',
        "Tab" => '\u{E004}',
        "Enter" => '\u{E007}',
        "Escape" => '\u{E00C}',
        "ArrowLeft" => '\u{E012}',
        "ArrowUp" => '\u{E013}',
        "ArrowRight" => '\u{E014}',
        "ArrowDown" => '\u{E015}',
        "Delete" => '\u{E017}',
        _ => {
            let mut chars = key.chars();
            return match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c.to_string()),
                _ => None,
            };
        }
    };
    Some(code.to_string())
}

struct Ctx {
    state: AppState,
    base: String,
    token: String,
    platform: String,
}

impl Ctx {
    async fn window(&self) -> (f64, f64) {
        let r = self
            .state
            .http
            .get(format!("{}/window/rect", self.base))
            .bearer_auth(&self.token)
            .timeout(std::time::Duration::from_secs(30))
            .send()
            .await;
        let v: Value = match r {
            Ok(r) => r.json().await.unwrap_or_default(),
            Err(_) => Value::Null,
        };
        (
            v["value"]["width"].as_f64().unwrap_or(390.0),
            v["value"]["height"].as_f64().unwrap_or(844.0),
        )
    }
}

pub async fn control(
    state: AppState,
    s: SessionRecord,
    req: Request,
) -> Result<Response, ApiError> {
    let device = state
        .store
        .device(s.pod.as_deref().unwrap_or_default())
        .await?
        .ok_or_else(|| ApiError::not_found("device"))?;
    let upstream = state
        .store
        .session_field(&s.id, "upstream")
        .await?
        .ok_or_else(|| ApiError::not_found("session"))?;
    let ws = WebSocketUpgrade::from_request(req, &())
        .await
        .map_err(|e| {
            ApiError::new(
                axum::http::StatusCode::BAD_REQUEST,
                "not_websocket",
                e.to_string(),
            )
        })?;
    let open = state.open.token();
    let ctx = Ctx {
        base: format!("{}/session/{upstream}", super::appium_base(&device)),
        token: device.agent_token.clone(),
        platform: device.platform.clone(),
        state,
    };
    let id = s.id.clone();
    Ok(ws
        .on_upgrade(async move |socket| {
            let store = ctx.state.store.clone();
            tokio::select! {
                () = run(ctx, &id, socket) => {}
                () = ended(&store, &id) => {}
            }
            drop(open);
        })
        .into_response())
}

/// Resolves once the session is over, so that a forgotten tab does not keep its socket open.
async fn ended(store: &Store, id: &str) {
    loop {
        tokio::time::sleep(ENDED_EVERY).await;
        match store.session(id).await {
            Ok(Some(s)) if s.state == SessionState::Running.as_str() => {}
            Ok(_) => return,
            Err(e) => tracing::debug!(error = %e, "cannot tell if the session is over"),
        }
    }
}

async fn run(ctx: Ctx, id: &str, mut socket: WebSocket) {
    let (mut w, mut h) = ctx.window().await;
    let hello = json!({"type": "hello", "kind": "device", "width": w, "height": h});
    if socket
        .send(Message::Text(hello.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    while let Some(Ok(msg)) = socket.recv().await {
        let Message::Text(text) = msg else { continue };
        if text.len() > 16 * 1024 {
            continue;
        }
        let Ok(input) = serde_json::from_str::<DeviceInput>(&text) else {
            continue;
        };
        let _ = ctx.state.store.touch_device_session(id).await;
        let Some((path, body)) = appium_call(&input, &ctx.platform, w, h) else {
            continue;
        };
        let _ = ctx
            .state
            .http
            .post(format!("{}/{path}", ctx.base))
            .bearer_auth(&ctx.token)
            .timeout(Duration::from_secs(60))
            .json(&body)
            .send()
            .await;
        if matches!(input, DeviceInput::Rotate { .. }) {
            (w, h) = ctx.window().await;
            let _ = socket
                .send(Message::Text(
                    json!({"type": "hello", "kind": "device", "width": w, "height": h})
                        .to_string()
                        .into(),
                ))
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_maps_fractions_to_points() {
        let (path, body) =
            appium_call(&DeviceInput::Tap { x: 0.5, y: 0.25 }, "ios", 400.0, 800.0).unwrap();
        assert_eq!(path, "actions");
        assert_eq!(body["actions"][0]["actions"][0]["x"], 200.0);
        assert_eq!(body["actions"][0]["actions"][0]["y"], 200.0);
    }

    #[test]
    fn buttons_differ_per_platform() {
        let back = DeviceInput::Button {
            name: "back".into(),
        };
        assert!(appium_call(&back, "android", 1.0, 1.0).is_some());
        assert!(appium_call(&back, "ios", 1.0, 1.0).is_none());
    }

    #[test]
    fn named_keys_use_webdriver_codes() {
        let (_, body) = appium_call(
            &DeviceInput::Key {
                key: "Backspace".into(),
            },
            "ios",
            1.0,
            1.0,
        )
        .unwrap();
        assert_eq!(body["actions"][0]["actions"][0]["value"], "\u{E003}");
        assert!(appium_call(&DeviceInput::Key { key: "Dead".into() }, "ios", 1.0, 1.0).is_none());
    }

    #[test]
    fn text_becomes_key_actions() {
        let (_, body) = appium_call(
            &DeviceInput::Text { text: "hi".into() },
            "android",
            1.0,
            1.0,
        )
        .unwrap();
        assert_eq!(body["actions"][0]["actions"].as_array().unwrap().len(), 4);
    }
}
