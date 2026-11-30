//! Browser and device tools over the real protocol against a fake farm's WebDriver endpoint.

mod common;

use common::farm::{self, Farm, KEY, PNG_B64};
use common::{Client, image_of, is_error, json_of, text_of};
use serde_json::json;

#[tokio::test]
async fn a_browser_session_end_to_end() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;

    let opened = c
        .call(
            "browser_open",
            json!({"engine": "firefox", "url": "https://example.com", "pool": "ff"}),
        )
        .await;
    assert!(!is_error(&opened), "{opened}");
    let info = json_of(&opened);
    assert_eq!(info["sessionId"], "web1");
    assert_eq!(info["title"], "Example Domain");
    assert_eq!(info["liveView"], format!("{url}/sessions/web1"));
    assert_eq!(
        image_of(&opened),
        Some((PNG_B64.into(), "image/png".into()))
    );
    let new = &farm.matching("POST", "/wd/hub/session")[0];
    assert_eq!(
        new.body["capabilities"]["alwaysMatch"]["browserName"],
        "firefox"
    );
    assert_eq!(
        new.body["capabilities"]["alwaysMatch"]["hearth:options"]["pool"],
        "ff"
    );
    assert_eq!(new.headers["authorization"], format!("Bearer {KEY}"));

    let nav = c
        .call("browser_navigate", json!({"url": "https://example.org"}))
        .await;
    assert_eq!(json_of(&nav)["url"], "https://example.com/");
    assert_eq!(
        farm.matching("POST", "/session/web1/url")
            .last()
            .expect("url")
            .body["url"],
        "https://example.org"
    );

    let click = c.call("browser_click", json!({"selector": "a"})).await;
    assert!(!is_error(&click), "{click}");
    assert_eq!(farm.matching("POST", "/element/el-1/click").len(), 1);

    let typed = c
        .call(
            "browser_type",
            json!({"selector": "#q", "text": "hearth", "clear": true, "press_enter": true}),
        )
        .await;
    assert!(text_of(&typed).contains("pressed Enter"));
    assert_eq!(farm.matching("POST", "/element/el-1/clear").len(), 1);
    let value = &farm.matching("POST", "/element/el-1/value")[0];
    assert_eq!(value.body["text"], "hearth\u{E007}");

    let text = text_of(&c.call("browser_text", json!({})).await);
    assert!(text.contains("[truncated: showing the first 20480 of 30000 bytes]"));
    assert_eq!(
        farm.matching("POST", "/session/web1/element")[0].body["using"],
        "css selector"
    );

    let shot = c
        .call("browser_screenshot", json!({"selector": "h1"}))
        .await;
    assert!(image_of(&shot).is_some());
    assert_eq!(farm.matching("GET", "/element/el-1/screenshot").len(), 1);

    let eval = c
        .call("browser_eval", json!({"script": "return 42", "args": [1]}))
        .await;
    assert_eq!(json_of(&eval)["answer"], 42);
    assert_eq!(json_of(&eval)["args"], json!([1]));

    let closed = c.call("browser_close", json!({})).await;
    assert!(text_of(&closed).contains("Closed session web1"));
    assert_eq!(farm.matching("DELETE", "/wd/hub/session/web1").len(), 1);

    let after = c.call("browser_text", json!({})).await;
    assert!(is_error(&after) && text_of(&after).contains("browser_open"));
}

#[tokio::test]
async fn webdriver_errors_carry_the_w3c_message() {
    let url = farm::start(Farm::default()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    c.call("browser_open", json!({})).await;
    let missing = c
        .call("browser_click", json!({"selector": "#missing"}))
        .await;
    assert!(is_error(&missing));
    assert_eq!(
        text_of(&missing),
        "no element matches #missing (HTTP 404, no such element)"
    );
    let gone = c
        .call("browser_screenshot", json!({"session_id": "gone"}))
        .await;
    assert!(text_of(&gone).contains("invalid session id"));
}

#[tokio::test]
async fn a_refused_browser_is_a_tool_error() {
    let url = farm::start(Farm::default()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let r = c.call("browser_open", json!({"engine": "safari"})).await;
    assert!(
        is_error(&r),
        "an unknown engine is refused before the farm is called"
    );
}

#[tokio::test]
async fn a_device_session_end_to_end() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;

    let opened = c
        .call(
            "device_open",
            json!({"platform": "ios", "pool": "iphone", "app": "hearth:app:9f2c"}),
        )
        .await;
    assert!(!is_error(&opened), "{opened}");
    assert_eq!(json_of(&opened)["sessionId"], "dev1");
    assert!(image_of(&opened).is_some());
    let caps = &farm.matching("POST", "/wd/hub/session")[0].body["capabilities"]["alwaysMatch"];
    assert_eq!(caps["platformName"], "iOS");
    assert_eq!(caps["appium:automationName"], "XCUITest");
    assert_eq!(caps["appium:app"], "hearth:app:9f2c");
    assert_eq!(caps["hearth:options"]["pool"], "iphone");

    c.call("device_tap", json!({"x": 100, "y": 200.4})).await;
    let tap = &farm.matching("POST", "/session/dev1/actions")[0].body["actions"][0];
    assert_eq!(tap["parameters"]["pointerType"], "touch");
    assert_eq!(tap["actions"][0]["x"], 100.0);
    assert_eq!(tap["actions"][0]["y"], 200.0);

    c.call("device_type", json!({"text": "hi"})).await;
    let keys = &farm.matching("POST", "/session/dev1/actions")[1].body["actions"][0];
    assert_eq!(keys["type"], "key");
    assert_eq!(keys["actions"].as_array().map(Vec::len), Some(4));

    let shot = c.call("device_screenshot", json!({})).await;
    assert_eq!(image_of(&shot).map(|i| i.1), Some("image/png".into()));
    let source = c.call("device_source", json!({})).await;
    assert!(text_of(&source).contains("Settings"));

    let closed = c.call("device_close", json!({})).await;
    assert!(!is_error(&closed));
    assert_eq!(farm.matching("DELETE", "/wd/hub/session/dev1").len(), 1);
}

#[tokio::test]
async fn device_inputs_are_checked_first() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let bad_app = c
        .call(
            "device_open",
            json!({"platform": "android", "app": "https://x/a.apk"}),
        )
        .await;
    assert!(is_error(&bad_app) && text_of(&bad_app).contains("upload_app"));
    let no_session = c.call("device_tap", json!({"x": 1, "y": 1})).await;
    assert!(is_error(&no_session) && text_of(&no_session).contains("device_open"));
    let negative = c
        .call("device_tap", json!({"x": -1, "y": 1, "session_id": "dev1"}))
        .await;
    assert!(is_error(&negative));
    assert!(farm.matching("POST", "/wd/hub/session").is_empty());
}

#[tokio::test]
async fn sessions_left_open_are_closed_when_the_client_leaves() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    c.call("browser_open", json!({})).await;
    c.call("device_open", json!({"platform": "android"})).await;
    c.shutdown().await.expect("clean exit");
    assert_eq!(farm.matching("DELETE", "/wd/hub/session/web1").len(), 1);
    assert_eq!(farm.matching("DELETE", "/wd/hub/session/dev1").len(), 1);
}
