//! The agent against a fake gateway and a fake device: heartbeat, auth, prepare, release,
//! artifacts, app cache, failed resets and the live view.

mod common;

use std::sync::atomic::Ordering;

use common::{app_sha, harness};
use serde_json::{Value, json};

#[tokio::test]
async fn heartbeat_reports_devices_with_host_prefix() {
    let h = harness().await;
    let hb = h.wait_state("ready").await;
    let v = serde_json::to_value(&hb).expect("json");
    assert_eq!(v["host"], "host1");
    assert_eq!(v["agentUrl"], "http://agent.test:4800");
    assert_eq!(v["agentToken"], h.agent.token.as_str());
    assert!(h.agent.token.len() >= 32);
    let d = &v["devices"][0];
    assert!(d["id"].as_str().expect("id").starts_with("host1-"));
    assert_eq!(d["pool"], "fake-pool");
    assert_eq!(d["platform"], "android");
    assert_eq!(d["deviceName"], "Fake Phone");
    assert_eq!(d["osVersion"], "15");
    assert_eq!(d["appiumUrl"], "http://127.0.0.1:4723");
    assert_eq!(d["caps"]["appium:udid"], "emulator-5554");
    assert!(d["session"].is_null());
    assert_eq!(h.gateway.unauthorized.load(Ordering::SeqCst), 0);
    assert_eq!(h.device.calls()[0], "boot");
}

#[tokio::test]
async fn calls_without_the_agent_token_are_refused() {
    let h = harness().await;
    h.wait_state("ready").await;
    let r = h
        .post(
            "/devices/host1-fake-pool-1/prepare",
            "wrong",
            json!({"session": "s1"}),
        )
        .await;
    assert_eq!(r.status(), 401);
    let r = h
        .http
        .post(format!("{}/devices/host1-fake-pool-1/release", h.agent_url))
        .json(&json!({"session": "s1"}))
        .send()
        .await
        .expect("request");
    assert_eq!(r.status(), 401);
    let r = h
        .http
        .get(format!("{}/healthz", h.agent_url))
        .send()
        .await
        .expect("request");
    assert_eq!(r.status(), 200);
    assert!(h.device.calls().iter().all(|c| c != "record"));
}

#[tokio::test]
async fn prepare_release_cycle_uploads_and_resets() {
    let h = harness().await;
    h.wait_state("ready").await;
    let token = h.agent.token.clone();
    let app = json!({"sha256": app_sha(), "name": "demo.apk"});

    let r = h
        .post(
            "/devices/host1-fake-pool-1/prepare",
            &token,
            json!({"session": "sess-1", "app": app}),
        )
        .await;
    assert_eq!(r.status(), 200);
    let body: Value = r.json().await.expect("json");
    assert_eq!(
        body["caps"]["appium:appPackage"],
        "com.testzeus.hearth.demo"
    );
    assert_eq!(
        body["caps"]["appium:udid"], "emulator-5554",
        "device caps are included"
    );

    let hb = serde_json::to_value(h.wait_state("busy").await).expect("json");
    assert_eq!(hb["devices"][0]["session"], "sess-1");

    // A busy device cannot be leased again.
    let r = h
        .post(
            "/devices/host1-fake-pool-1/prepare",
            &token,
            json!({"session": "sess-2"}),
        )
        .await;
    assert_eq!(r.status(), 409);
    // Releasing someone else's session is refused.
    let r = h
        .post(
            "/devices/host1-fake-pool-1/release",
            &token,
            json!({"session": "other"}),
        )
        .await;
    assert_eq!(r.status(), 409);

    let r = h
        .post(
            "/devices/host1-fake-pool-1/release",
            &token,
            json!({"session": "sess-1"}),
        )
        .await;
    assert_eq!(r.status(), 202);
    // Repeating a release is harmless.
    let r = h
        .post(
            "/devices/host1-fake-pool-1/release",
            &token,
            json!({"session": "sess-1"}),
        )
        .await;
    assert_eq!(r.status(), 202);

    let hb = serde_json::to_value(h.wait_state("ready").await).expect("json");
    assert!(hb["devices"][0]["session"].is_null());
    {
        let arts = h.gateway.artifacts.lock().expect("lock");
        assert_eq!(
            arts.get("sess-1/video.mp4").map(Vec::as_slice),
            Some(&b"fake video"[..])
        );
        assert_eq!(
            arts.get("sess-1/device.log").map(Vec::as_slice),
            Some(&b"fake log"[..])
        );
    }
    assert_eq!(
        h.device.calls(),
        ["boot", "install apk", "record", "stop", "reset"]
    );

    // The second session with the same app uses the cached copy.
    let r = h
        .post(
            "/devices/host1-fake-pool-1/prepare",
            &token,
            json!({"session": "sess-3", "app": app}),
        )
        .await;
    assert_eq!(r.status(), 200);
    assert_eq!(h.gateway.downloads.load(Ordering::SeqCst), 1);
}

/// Runs one session and waits until its device is free again.
async fn one_session(h: &common::Harness, session: &str) {
    h.wait_state("ready").await;
    let token = h.agent.token.clone();
    for (call, status) in [("prepare", 200), ("release", 202)] {
        let path = format!("/devices/host1-fake-pool-1/{call}");
        let r = h.post(&path, &token, json!({"session": session})).await;
        assert_eq!(r.status(), status);
        h.wait_state(if call == "prepare" { "busy" } else { "ready" })
            .await;
    }
}

fn fail_uploads(h: &common::Harness, name: &str, times: u32) {
    let mut failing = h.gateway.failing_uploads.lock().expect("lock");
    failing.insert(name.into(), times);
}

#[tokio::test]
async fn a_lost_video_is_reported_and_kept_and_the_log_still_arrives() {
    let h = harness().await;
    fail_uploads(&h, "video.mp4", 99);
    one_session(&h, "sess-1").await;
    assert_eq!(
        *h.gateway.lost.lock().expect("lock"),
        [(
            "sess-1".to_string(),
            json!({"error": "video.mp4 was not saved: the farm answered 500"})
        )]
    );
    let stored: Vec<_> = {
        let artifacts = h.gateway.artifacts.lock().expect("lock");
        artifacts.keys().cloned().collect()
    };
    assert_eq!(stored, ["sess-1/device.log"]);
    let kept = h.work.path().join("unsent/sess-1/video.mp4");
    assert_eq!(std::fs::read(kept).expect("kept"), b"fake video");
    let uploaded = h.work.path().join("unsent/sess-1/device.log");
    assert!(!uploaded.exists(), "only what the farm did not take stays");
    assert!(!h.work.path().join("sessions/sess-1").exists());
}

#[tokio::test]
async fn a_log_the_device_does_not_give_is_reported() {
    let h = harness().await;
    h.device.no_log.store(true, Ordering::SeqCst);
    one_session(&h, "sess-1").await;
    assert_eq!(
        h.gateway.lost.lock().expect("lock")[0].1,
        json!({"error": "device.log was not saved: the device did not give it"})
    );
    let artifacts = h.gateway.artifacts.lock().expect("lock");
    assert!(artifacts.contains_key("sess-1/video.mp4"));
}

#[tokio::test]
async fn an_upload_that_fails_once_is_tried_again() {
    let h = harness().await;
    fail_uploads(&h, "video.mp4", 1);
    fail_uploads(&h, "device.log", 1);
    one_session(&h, "sess-1").await;
    assert_eq!(h.gateway.artifacts.lock().expect("lock").len(), 2);
    assert!(h.gateway.lost.lock().expect("lock").is_empty());
    assert!(!h.work.path().join("unsent").exists());
}

/// The gateway ended the session but its release call never reached the agent (a network blip,
/// a gateway restart). The next heartbeat reply tells the agent, which uploads and resets.
#[tokio::test]
async fn a_session_the_farm_ended_is_released_from_the_heartbeat() {
    let h = harness().await;
    h.wait_state("ready").await;
    let token = h.agent.token.clone();
    let r = h
        .post(
            "/devices/host1-fake-pool-1/prepare",
            &token,
            json!({"session": "sess-lost"}),
        )
        .await;
    assert_eq!(r.status(), 200);
    h.wait_state("busy").await;
    // An order for a session the device does not hold is ignored.
    h.gateway
        .release
        .lock()
        .expect("lock")
        .push(json!({"device": "host1-fake-pool-1", "session": "someone-else"}));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let hb = serde_json::to_value(h.wait_state("busy").await).expect("json");
    assert_eq!(hb["devices"][0]["session"], "sess-lost");

    h.gateway
        .release
        .lock()
        .expect("lock")
        .push(json!({"device": "host1-fake-pool-1", "session": "sess-lost"}));
    let hb = serde_json::to_value(h.wait_state("ready").await).expect("json");
    assert!(hb["devices"][0]["session"].is_null());
    assert_eq!(
        h.gateway
            .artifacts
            .lock()
            .expect("lock")
            .get("sess-lost/video.mp4")
            .map(Vec::as_slice),
        Some(&b"fake video"[..]),
        "the recording is uploaded, not lost"
    );
    assert!(h.device.calls().ends_with(&["stop".into(), "reset".into()]));
}

#[tokio::test]
async fn bad_app_checksum_fails_prepare_and_frees_the_device() {
    let h = harness().await;
    h.wait_state("ready").await;
    let token = h.agent.token.clone();
    let app = json!({"sha256": "0".repeat(64), "name": "x.apk"});
    let r = h
        .post(
            "/devices/host1-fake-pool-1/prepare",
            &token,
            json!({"session": "s9", "app": app}),
        )
        .await;
    assert_eq!(r.status(), 500);
    let body: Value = r.json().await.expect("json");
    assert!(body["error"].as_str().expect("error").contains("checksum"));
    h.wait_state("ready").await;
    assert!(h.device.calls().contains(&"reset".to_string()));
}

#[tokio::test]
async fn unknown_device_and_bad_session_ids() {
    let h = harness().await;
    h.wait_state("ready").await;
    let token = h.agent.token.clone();
    let r = h
        .post(
            "/devices/host1-nope-1/prepare",
            &token,
            json!({"session": "s1"}),
        )
        .await;
    assert_eq!(r.status(), 404);
    let r = h
        .post(
            "/devices/host1-fake-pool-1/prepare",
            &token,
            json!({"session": "../x"}),
        )
        .await;
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn two_failed_resets_fail_the_device_then_it_recovers() {
    let h = harness().await;
    h.wait_state("ready").await;
    let token = h.agent.token.clone();
    h.device.failing_resets.store(2, Ordering::SeqCst);
    let r = h
        .post(
            "/devices/host1-fake-pool-1/prepare",
            &token,
            json!({"session": "s1"}),
        )
        .await;
    assert_eq!(r.status(), 200);
    let r = h
        .post(
            "/devices/host1-fake-pool-1/release",
            &token,
            json!({"session": "s1"}),
        )
        .await;
    assert_eq!(r.status(), 202);
    h.wait_seen("failed").await;
    let resets = h.device.calls().iter().filter(|c| *c == "reset").count();
    assert_eq!(resets, 2);
    // The recovery loop boots it again.
    h.wait_state("ready").await;
}

#[tokio::test]
async fn stream_serves_multipart_jpeg() {
    let h = harness().await;
    h.wait_state("ready").await;
    let r = h
        .http
        .get(format!("{}/devices/host1-fake-pool-1/stream", h.agent_url))
        .bearer_auth(&h.agent.token)
        .send()
        .await
        .expect("request");
    assert_eq!(r.status(), 200);
    let ct = r.headers()["content-type"]
        .to_str()
        .expect("ascii")
        .to_string();
    assert!(ct.starts_with("multipart/x-mixed-replace; boundary="));
    let body = r.bytes().await.expect("body");
    let mut parser = hearth_agent::mjpeg::PartParser::default();
    parser.push(&body);
    assert_eq!(
        &parser.next_part().expect("ok").expect("frame")[..],
        b"\xff\xd8jpeg1\xff\xd9"
    );
    assert_eq!(
        &parser.next_part().expect("ok").expect("frame")[..],
        b"\xff\xd8jpeg2\xff\xd9"
    );
}
