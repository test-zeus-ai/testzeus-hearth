//! Live view and take control: an MJPEG stream of the virtual screen, and mouse and keyboard
//! input injected with xdotool. Both work the same for every engine, because they act on the
//! screen, not on the browser.

use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use tokio::process::Command;
use tokio_util::io::ReaderStream;

use crate::{Node, forbidden, session};

/// Viewers at once per pod; each runs its own encoder.
const MAX_VIEWERS: usize = 4;
static VIEWERS: AtomicUsize = AtomicUsize::new(0);

struct ViewerSlot;
impl Drop for ViewerSlot {
    fn drop(&mut self) {
        VIEWERS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// `GET /live`: `multipart/x-mixed-replace` JPEG frames, ready for an `<img>`.
#[derive(Deserialize)]
pub struct LiveQuery {
    #[serde(default)]
    frame: Option<u8>,
}

/// `GET /live?frame=1`: one JPEG of the screen, for thumbnails.
async fn snapshot(node: &Node) -> Response {
    let d = &node.cfg.display;
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-f", "x11grab"])
        .args(["-video_size", &format!("{}x{}", d.width, d.height)])
        .args(["-i", &format!("{}.0", d.display)])
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=480:-2",
            "-q:v",
            "6",
            "-f",
            "image2",
            "-c:v",
            "mjpeg",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() && !o.stdout.is_empty() => (
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            o.stdout,
        )
            .into_response(),
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

pub async fn mjpeg(
    State(node): State<Arc<Node>>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<LiveQuery>,
) -> Response {
    if !node.authorized(&headers) {
        return forbidden();
    }
    if VIEWERS.fetch_add(1, Ordering::Relaxed) >= MAX_VIEWERS {
        VIEWERS.fetch_sub(1, Ordering::Relaxed);
        return (StatusCode::TOO_MANY_REQUESTS, "too many viewers").into_response();
    }
    let slot = ViewerSlot;
    if q.frame == Some(1) {
        // Snapshots count as viewers too, so a flood cannot start unbounded encoders.
        let resp = snapshot(&node).await;
        drop(slot);
        return resp;
    }
    let d = &node.cfg.display;
    let child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "x11grab",
            "-draw_mouse",
            "1",
        ])
        .args([
            "-framerate",
            "8",
            "-video_size",
            &format!("{}x{}", d.width, d.height),
        ])
        .args(["-i", &format!("{}.0", d.display)])
        .args([
            "-vf",
            "scale='min(1280,iw)':-2",
            "-q:v",
            "7",
            "-f",
            "mpjpeg",
            "-boundary_tag",
            "frame",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("cannot start the encoder: {e}"),
            )
                .into_response();
        }
    };
    let Some(stdout) = child.stdout.take() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    // The stream owns the encoder and the viewer slot; both go when the viewer leaves.
    let stream = futures::StreamExt::map(ReaderStream::new(stdout), move |chunk| {
        let _keep = (&child, &slot);
        chunk
    });
    (
        [
            (
                header::CONTENT_TYPE,
                "multipart/x-mixed-replace; boundary=frame",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

/// Input from the UI, with coordinates as fractions of the screen.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Input {
    Mouse {
        action: String,
        x: f64,
        y: f64,
        #[serde(default)]
        button: Option<String>,
        #[serde(default, rename = "deltaY")]
        delta_y: Option<f64>,
    },
    Key {
        action: String,
        key: String,
    },
    Text {
        text: String,
    },
}

/// `GET /control`: a WebSocket of [`Input`] events.
pub async fn control(
    State(node): State<Arc<Node>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !node.authorized(&headers) {
        return forbidden();
    }
    ws.on_upgrade(move |socket| run_control(node, socket))
}

async fn run_control(node: Arc<Node>, mut socket: WebSocket) {
    let d = &node.cfg.display;
    let hello = json!({"type": "hello", "kind": "browser", "width": d.width, "height": d.height});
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
        let Ok(input) = serde_json::from_str::<Input>(&text) else {
            continue;
        };
        session::touch(&node).await;
        for args in xdotool_args(&input, d.width, d.height) {
            let _ = Command::new("xdotool")
                .args(&args)
                .env("DISPLAY", &d.display)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
    }
}

fn button_number(b: Option<&str>) -> &'static str {
    match b {
        Some("middle") => "2",
        Some("right") => "3",
        _ => "1",
    }
}

/// The xdotool calls that perform one input.
pub fn xdotool_args(input: &Input, width: u32, height: u32) -> Vec<Vec<String>> {
    let px = |f: f64, max: u32| {
        ((f.clamp(0.0, 1.0) * max as f64).round() as u32)
            .min(max.saturating_sub(1))
            .to_string()
    };
    let v = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match input {
        Input::Mouse {
            action,
            x,
            y,
            button,
            delta_y,
        } => {
            let mv = vec!["mousemove".to_string(), px(*x, width), px(*y, height)];
            let b = button_number(button.as_deref());
            match action.as_str() {
                "move" => vec![mv],
                "down" => vec![mv, v(&["mousedown", b])],
                "up" => vec![mv, v(&["mouseup", b])],
                "wheel" => {
                    let dy = delta_y.unwrap_or(0.0);
                    let clicks = ((dy.abs() / 40.0).ceil() as u32).clamp(1, 10).to_string();
                    let wheel = if dy < 0.0 { "4" } else { "5" };
                    vec![mv, v(&["click", "--repeat", &clicks, wheel])]
                }
                _ => vec![],
            }
        }
        Input::Key { action, key } => {
            let Some(sym) = keysym(key) else {
                return vec![];
            };
            match action.as_str() {
                "down" => vec![v(&["keydown", &sym])],
                "up" => vec![v(&["keyup", &sym])],
                _ => vec![v(&["key", &sym])],
            }
        }
        Input::Text { text } if !text.is_empty() => vec![v(&["type", "--delay", "8", "--", text])],
        Input::Text { .. } => vec![],
    }
}

/// X keysym for a DOM `KeyboardEvent.key`.
pub fn keysym(key: &str) -> Option<String> {
    let named = match key {
        "Enter" => "Return",
        "Backspace" => "BackSpace",
        "Tab" => "Tab",
        "Escape" => "Escape",
        "Delete" => "Delete",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        "Home" => "Home",
        "End" => "End",
        "PageUp" => "Prior",
        "PageDown" => "Next",
        "Shift" => "Shift_L",
        "Control" => "Control_L",
        "Alt" => "Alt_L",
        "Meta" => "Super_L",
        // Printable ASCII symbols by their X keysym names; xdotool adds Shift where one needs it.
        " " => "space",
        "!" => "exclam",
        "\"" => "quotedbl",
        "#" => "numbersign",
        "$" => "dollar",
        "%" => "percent",
        "&" => "ampersand",
        "'" => "apostrophe",
        "(" => "parenleft",
        ")" => "parenright",
        "*" => "asterisk",
        "+" => "plus",
        "," => "comma",
        "-" => "minus",
        "." => "period",
        "/" => "slash",
        ":" => "colon",
        ";" => "semicolon",
        "<" => "less",
        "=" => "equal",
        ">" => "greater",
        "?" => "question",
        "@" => "at",
        "[" => "bracketleft",
        "\\" => "backslash",
        "]" => "bracketright",
        "^" => "asciicircum",
        "_" => "underscore",
        "`" => "grave",
        "{" => "braceleft",
        "|" => "bar",
        "}" => "braceright",
        "~" => "asciitilde",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.to_string());
    }
    if key.len() >= 2
        && key.starts_with('F')
        && key[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n))
    {
        return Some(key.to_string());
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Input {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn mouse_down_moves_then_presses() {
        let i = parse(r#"{"type":"mouse","action":"down","x":0.5,"y":1.0,"button":"right"}"#);
        assert_eq!(
            xdotool_args(&i, 1280, 800),
            vec![vec!["mousemove", "640", "799"], vec!["mousedown", "3"]]
        );
    }

    #[test]
    fn wheel_scrolls_in_steps() {
        let i = parse(r#"{"type":"mouse","action":"wheel","x":0,"y":0,"deltaY":-120}"#);
        assert_eq!(
            xdotool_args(&i, 100, 100)[1],
            vec!["click", "--repeat", "3", "4"]
        );
    }

    #[test]
    fn keys_map_to_keysyms() {
        assert_eq!(keysym("Enter").as_deref(), Some("Return"));
        assert_eq!(keysym("a").as_deref(), Some("a"));
        assert_eq!(keysym("F5").as_deref(), Some("F5"));
        assert_eq!(keysym("Dead"), None);
        // Every printable ASCII character has a keysym, so nothing a person types is dropped.
        for c in (0x20u8..0x7f).map(char::from) {
            assert!(keysym(&c.to_string()).is_some(), "no keysym for {c:?}");
        }
        assert_eq!(keysym("_").as_deref(), Some("underscore"));
        let i = parse(r#"{"type":"key","action":"down","key":"ArrowLeft"}"#);
        assert_eq!(xdotool_args(&i, 1, 1), vec![vec!["keydown", "Left"]]);
    }

    #[test]
    fn text_is_typed_literally() {
        let i = parse(r#"{"type":"text","text":"-rf hi"}"#);
        assert_eq!(
            xdotool_args(&i, 1, 1),
            vec![vec!["type", "--delay", "8", "--", "-rf hi"]]
        );
    }
}
