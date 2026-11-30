//! Runs the Lua scripts against a real Redis. Set `HEARTH_TEST_REDIS=redis://127.0.0.1:6379`.

use hearth_core::auth::random_token;
use hearth_core::store::{Claim, PodInfo, Store};

async fn store() -> Option<Store> {
    let url = std::env::var("HEARTH_TEST_REDIS").ok()?;
    Some(
        Store::connect(&url, &format!("test-{}", random_token(4)))
            .await
            .unwrap(),
    )
}

fn pod(name: &str) -> PodInfo {
    PodInfo {
        name: name.into(),
        pool: "p".into(),
        addr: "10.0.0.1:3000".into(),
        token: "t".into(),
        state: "ready".into(),
        session: None,
        heartbeat_ms: 0,
    }
}

#[tokio::test]
async fn oldest_waiter_gets_the_pod_first() {
    let Some(s) = store().await else { return };
    s.enqueue("p", "w1").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    s.enqueue("p", "w2").await.unwrap();
    assert_eq!(
        s.claim("p", "w2", "s2").await.unwrap(),
        Claim::Waiting { position: 1 }
    );
    assert_eq!(
        s.claim("p", "w1", "s1").await.unwrap(),
        Claim::Waiting { position: 0 }
    );

    s.register_pod(&pod("a")).await.unwrap();
    assert_eq!(
        s.claim("p", "w2", "s2").await.unwrap(),
        Claim::Waiting { position: 1 }
    );
    assert_eq!(
        s.claim("p", "w1", "s1").await.unwrap(),
        Claim::Pod("a".into())
    );
    let a = s.pod("a").await.unwrap().unwrap();
    assert_eq!(
        (a.state.as_str(), a.session.as_deref()),
        ("leased", Some("s1"))
    );
    assert_eq!(
        s.claim("p", "w2", "s2").await.unwrap(),
        Claim::Waiting { position: 0 }
    );
}

#[tokio::test]
async fn a_waiter_that_stops_polling_loses_its_place() {
    let Some(s) = store().await else { return };
    s.enqueue("p", "ghost").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    s.enqueue("p", "here").await.unwrap();
    // The ghost's liveness key expires, but its queue entry is left behind.
    let url = std::env::var("HEARTH_TEST_REDIS").unwrap();
    let mut c = redis::Client::open(url)
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: () = redis::cmd("DEL")
        .arg(s.keys().waiter("ghost"))
        .query_async(&mut c)
        .await
        .unwrap();
    s.register_pod(&pod("b")).await.unwrap();
    assert_eq!(
        s.claim("p", "here", "s").await.unwrap(),
        Claim::Pod("b".into())
    );
}

#[tokio::test]
async fn team_limit_is_enforced_atomically() {
    let Some(s) = store().await else { return };
    s.set_team_limit("t", 2).await.unwrap();
    assert!(s.reserve_team_slot("t").await.unwrap());
    assert!(s.reserve_team_slot("t").await.unwrap());
    assert!(!s.reserve_team_slot("t").await.unwrap());
    s.release_team_slot("t").await.unwrap();
    assert!(s.reserve_team_slot("t").await.unwrap());
}

#[tokio::test]
async fn retiring_a_claimed_pod_fails() {
    let Some(s) = store().await else { return };
    s.register_pod(&pod("c")).await.unwrap();
    s.enqueue("p", "w").await.unwrap();
    assert_eq!(
        s.claim("p", "w", "s").await.unwrap(),
        Claim::Pod("c".into())
    );
    assert!(!s.retire_ready("p", "c").await.unwrap());
}

fn heartbeat(host: &str, id: &str) -> hearth_core::devices::Heartbeat {
    serde_json::from_value(serde_json::json!({
        "host": host, "agentUrl": "http://10.0.0.9:4800", "agentToken": "t",
        "devices": [{"id": id, "pool": "pix", "platform": "android", "state": "ready",
                     "appiumUrl": "http://127.0.0.1:4723", "caps": {}, "session": null}]
    }))
    .unwrap()
}

#[tokio::test]
async fn a_host_cannot_take_over_another_hosts_device_or_a_browser_pod() {
    let Some(s) = store().await else { return };
    s.record_heartbeat(&heartbeat("mac-1", "mac-1-pix-1"))
        .await
        .unwrap();
    // Same id from another host: refused, and the record is unchanged.
    assert!(
        s.record_heartbeat(&heartbeat("mac", "mac-1-pix-1"))
            .await
            .is_err()
    );
    assert_eq!(
        s.device("mac-1-pix-1").await.unwrap().unwrap().host,
        "mac-1"
    );
    // A browser pod's record can never be overwritten by a heartbeat.
    s.register_pod(&pod("chromium-abcd")).await.unwrap();
    assert!(
        s.record_heartbeat(&heartbeat("chromium", "chromium-abcd"))
            .await
            .is_err()
    );
    assert_eq!(
        s.pod("chromium-abcd").await.unwrap().unwrap().addr,
        "10.0.0.1:3000"
    );
}

#[tokio::test]
async fn a_device_that_lost_its_session_is_given_back() {
    let Some(s) = store().await else { return };
    s.record_heartbeat(&heartbeat("mac-2", "mac-2-pix-1"))
        .await
        .unwrap();
    s.enqueue("pix", "w").await.unwrap();
    assert_eq!(
        s.claim("pix", "w", "sess").await.unwrap(),
        Claim::Pod("mac-2-pix-1".into())
    );
    // The agent restarts and reports the device ready with no session.
    let lost = s
        .record_heartbeat(&heartbeat("mac-2", "mac-2-pix-1"))
        .await
        .unwrap();
    assert_eq!(lost, vec!["sess".to_string()]);
}
