//! Against a real farm: drives a Chrome through the MCP tools.
//!
//! ```text
//! HEARTH_URL=http://localhost:8080 HEARTH_KEY=... cargo test -p hearth-mcp --test live -- --ignored
//! ```

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::{Client, image_of, is_error, json_of, text_of};
use serde_json::json;

const PAGE: &str = r#"<!doctype html><title>Hearth MCP</title>
<input id="q"><button id="go" onclick="document.getElementById('out').textContent = 'You typed: ' + document.getElementById('q').value">Go</button>
<p id="out">nothing yet</p>"#;

fn farm() -> Option<(String, String)> {
    Some((
        std::env::var("HEARTH_URL").ok()?,
        std::env::var("HEARTH_KEY").ok()?,
    ))
}

#[tokio::test]
#[ignore = "needs a farm: set HEARTH_URL and HEARTH_KEY"]
async fn drives_a_real_chrome() {
    let (url, key) = farm().expect("set HEARTH_URL and HEARTH_KEY");
    let (mut c, _) = Client::ready(&url, &key).await;

    let status = json_of(&c.call("farm_status", json!({})).await);
    assert!(
        status["pools"].as_array().is_some_and(|p| !p.is_empty()),
        "{status}"
    );

    let page = format!("data:text/html;base64,{}", STANDARD.encode(PAGE));
    let opened = c
        .call("browser_open", json!({"engine": "chrome", "url": page}))
        .await;
    assert!(!is_error(&opened), "{opened}");
    let id = json_of(&opened)["sessionId"]
        .as_str()
        .expect("session id")
        .to_owned();
    assert_eq!(json_of(&opened)["title"], "Hearth MCP");
    let (png, _) = image_of(&opened).expect("screenshot");
    assert!(
        STANDARD
            .decode(png)
            .expect("base64")
            .starts_with(b"\x89PNG")
    );

    let typed = c
        .call(
            "browser_type",
            json!({"selector": "#q", "text": "hello farm"}),
        )
        .await;
    assert!(!is_error(&typed), "{typed}");
    let clicked = c.call("browser_click", json!({"selector": "#go"})).await;
    assert!(!is_error(&clicked), "{clicked}");
    let out = c.call("browser_text", json!({"selector": "#out"})).await;
    assert_eq!(text_of(&out), "You typed: hello farm");

    let eval = c
        .call(
            "browser_eval",
            json!({"script": "return [document.title, arguments[0] * 2]", "args": [21]}),
        )
        .await;
    assert_eq!(json_of(&eval), json!(["Hearth MCP", 42]));

    let shot = c.call("browser_screenshot", json!({})).await;
    assert!(image_of(&shot).is_some(), "{shot}");
    let live = c
        .call("session_screenshot", json!({"session_id": id}))
        .await;
    let (jpeg, mime) = image_of(&live).expect("live frame");
    assert_eq!(mime, "image/jpeg");
    assert!(
        STANDARD
            .decode(jpeg)
            .expect("base64")
            .starts_with(&[0xFF, 0xD8])
    );

    let nav = c
        .call("browser_navigate", json!({"url": "https://example.com"}))
        .await;
    assert!(!is_error(&nav), "{nav}");
    assert_eq!(json_of(&nav)["title"], "Example Domain");

    let detail = json_of(&c.call("get_session", json!({"session_id": id})).await);
    assert_eq!(detail["state"], "running");
    assert_eq!(detail["protocol"], "webdriver");

    let closed = c.call("browser_close", json!({})).await;
    assert!(!is_error(&closed), "{closed}");
    let list = json_of(&c.call("list_sessions", json!({"limit": 20})).await);
    let listed = list["sessions"].as_array().expect("sessions");
    assert!(listed.iter().any(|s| s["id"] == json!(id)), "{list}");
    c.shutdown().await.expect("clean exit");
}
