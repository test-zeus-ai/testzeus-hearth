//! The MCP handshake, the tool list and farm-wide tools, over the real protocol against a fake farm.

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::farm::{self, Farm, JPEG, KEY};
use common::{Client, PROTOCOL, image_of, is_error, json_of, text_of};
use serde_json::json;

#[tokio::test]
async fn initialize_names_the_server_and_its_tools_capability() {
    let url = farm::start(Farm::default()).await;
    let (mut c, init) = Client::ready(&url, KEY).await;
    let result = &init["result"];
    assert_eq!(result["protocolVersion"], PROTOCOL);
    assert_eq!(result["serverInfo"]["name"], "hearth");
    assert!(result["capabilities"]["tools"].is_object());
    assert!(
        result["instructions"]
            .as_str()
            .unwrap_or_default()
            .contains("farm_status")
    );
    let ping = c.request("ping", json!({})).await;
    assert!(ping.get("result").is_some(), "{ping}");
    c.shutdown().await.expect("clean exit");
}

#[tokio::test]
async fn tools_list_has_every_tool_with_a_schema() {
    let url = farm::start(Farm::default()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let list = c.request("tools/list", json!({})).await;
    let tools = list["result"]["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 28);
    for t in tools {
        assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
        assert!(
            t["description"].as_str().is_some_and(|d| d.len() > 20),
            "{}",
            t["name"]
        );
    }
    let open = tools
        .iter()
        .find(|t| t["name"] == "device_open")
        .expect("device_open");
    assert_eq!(open["inputSchema"]["required"], json!(["platform"]));
    let status = tools
        .iter()
        .find(|t| t["name"] == "farm_status")
        .expect("farm_status");
    assert_eq!(status["annotations"]["readOnlyHint"], true);
}

#[tokio::test]
async fn every_tool_has_a_title_and_a_hint() {
    let url = farm::start(Farm::default()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let list = c.request("tools/list", json!({})).await;
    for t in list["result"]["tools"].as_array().expect("tools") {
        let name = &t["name"];
        assert!(t["title"].as_str().is_some_and(|s| !s.is_empty()), "{name}");
        let a = &t["annotations"];
        assert_eq!(a["title"], t["title"], "{name}");
        let read_only = a["readOnlyHint"].as_bool().expect("readOnlyHint");
        assert!(read_only || a["destructiveHint"].is_boolean(), "{name}");
        assert!(a["openWorldHint"].is_boolean(), "{name}");
    }
    c.shutdown().await.expect("clean exit");
}

#[tokio::test]
async fn without_a_key_tools_list_and_calls_explain_the_setup() {
    let url = farm::start(Farm::default()).await;
    let mut c = Client::connect_without_key(&url, "no API key: set HEARTH_KEY");
    c.initialize().await;
    let list = c.request("tools/list", json!({})).await;
    assert_eq!(list["result"]["tools"].as_array().expect("tools").len(), 28);
    let result = c.call("farm_status", json!({})).await;
    assert!(is_error(&result), "{result}");
    assert!(text_of(&result).contains("set HEARTH_KEY"), "{result}");
    c.shutdown().await.expect("clean exit");
}

#[tokio::test]
async fn farm_status_shapes_team_and_pools() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let status = json_of(&c.call("farm_status", json!({})).await);
    assert_eq!(status["team"], "qa");
    assert_eq!(status["running"], 1);
    assert_eq!(status["limit"], 4);
    assert_eq!(status["pools"][2]["name"], "pixel8");
    assert_eq!(status["pools"][2]["busy"], 1);
    assert_eq!(status["pools"][2]["queued"], 2);
    let me = farm.matching("GET", "/api/me");
    assert_eq!(me[0].headers["authorization"], format!("Bearer {KEY}"));
}

#[tokio::test]
async fn sessions_are_listed_and_detailed() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let list = json_of(
        &c.call("list_sessions", json!({"state": "done", "limit": 5}))
            .await,
    );
    assert_eq!(list["count"], 2);
    assert_eq!(list["sessions"][0]["durationSecs"], 30.0);
    assert_eq!(
        farm.matching("GET", "/api/sessions")[0].query,
        "limit=5&state=done"
    );

    let detail = json_of(&c.call("get_session", json!({"session_id": "s9"})).await);
    assert_eq!(detail["webUi"], format!("{url}/sessions/s9"));
    assert_eq!(
        detail["artifactUrls"]["video.mp4"],
        format!("{url}/api/sessions/s9/artifacts/video.mp4")
    );
}

#[tokio::test]
async fn farm_errors_become_tool_errors_with_the_farm_message() {
    let url = farm::start(Farm::default()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let missing = c
        .call("get_session", json!({"session_id": "missing"}))
        .await;
    assert!(is_error(&missing));
    assert_eq!(text_of(&missing), "no such session (HTTP 404, not_found)");

    let ended = c.call("stop_session", json!({"session_id": "ended"})).await;
    assert!(is_error(&ended));
    assert!(text_of(&ended).contains("not_running"));

    let bad_id = c.call("get_session", json!({"session_id": "../me"})).await;
    assert!(is_error(&bad_id));
    assert!(text_of(&bad_id).contains("not a session id"));
}

#[tokio::test]
async fn a_wrong_key_is_reported_without_echoing_it() {
    let url = farm::start(Farm::default()).await;
    let (mut c, _) = Client::ready(&url, "wrong-secret-key").await;
    let r = c.call("farm_status", json!({})).await;
    assert!(is_error(&r));
    let t = text_of(&r);
    assert!(
        t.contains("bad_key") && !t.contains("wrong-secret-key"),
        "{t}"
    );
}

#[tokio::test]
async fn bad_arguments_are_tool_errors() {
    let url = farm::start(Farm::default()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let r = c.call("list_sessions", json!({"state": "paused"})).await;
    assert!(is_error(&r), "{r}");
}

#[tokio::test]
async fn stop_and_screenshot_any_session() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let stopped = c.call("stop_session", json!({"session_id": "abc"})).await;
    assert!(!is_error(&stopped), "{stopped}");
    assert_eq!(farm.matching("DELETE", "/api/sessions/abc").len(), 1);

    let shot = c
        .call("session_screenshot", json!({"session_id": "abc"}))
        .await;
    let (data, mime) = image_of(&shot).expect("image");
    assert_eq!(mime, "image/jpeg");
    assert_eq!(STANDARD.decode(data).expect("base64"), JPEG);
    assert_eq!(
        farm.matching("GET", "/api/sessions/abc/live")[0].query,
        "frame=1"
    );
}

#[tokio::test]
async fn connection_info_never_shows_the_key() {
    let url = farm::start(Farm::default()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let r = c
        .call(
            "connection_info",
            json!({"framework": "playwright", "language": "js"}),
        )
        .await;
    let t = text_of(&r);
    assert!(t.contains("/playwright/chromium") && t.contains("process.env.HEARTH_KEY"));
    assert!(t.contains("this farm runs 1.65"));
    assert!(!t.contains(KEY));
    let bad = c
        .call(
            "connection_info",
            json!({"framework": "selenium", "engine": "webkit"}),
        )
        .await;
    assert!(is_error(&bad));
}

#[tokio::test]
async fn upload_app_streams_the_file_and_answers_its_ref() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let dir = std::env::temp_dir().join(format!("hearth-mcp-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let apk = dir.join("app-debug.apk");
    std::fs::write(&apk, vec![7u8; 4096]).expect("write");
    let (mut c, _) = Client::ready(&url, KEY).await;
    let r = c
        .call("upload_app", json!({"path": apk.to_string_lossy()}))
        .await;
    let out = json_of(&r);
    assert!(
        out["ref"]
            .as_str()
            .is_some_and(|r| r.starts_with("hearth:app:")),
        "{out}"
    );
    let seen = &farm.matching("POST", "/api/apps")[0];
    assert_eq!(seen.headers["x-filename"], "app-debug.apk");
    let ipa = c
        .call(
            "upload_app",
            json!({"path": dir.join("x.ipa").to_string_lossy()}),
        )
        .await;
    assert!(is_error(&ipa));
    let gone = c
        .call(
            "upload_app",
            json!({"path": dir.join("nope.apk").to_string_lossy()}),
        )
        .await;
    assert!(is_error(&gone) && text_of(&gone).contains("not a file"));
    std::fs::remove_dir_all(&dir).ok();
}
