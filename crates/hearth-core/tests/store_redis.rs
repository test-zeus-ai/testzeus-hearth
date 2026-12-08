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
    s.record_heartbeat(&heartbeat("mac-1", "mac-1-pix-1"), false)
        .await
        .unwrap();
    // Same id from another host: refused, and the record is unchanged.
    assert!(
        s.record_heartbeat(&heartbeat("mac", "mac-1-pix-1"), false)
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
        s.record_heartbeat(&heartbeat("chromium", "chromium-abcd"), false)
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
    s.record_heartbeat(&heartbeat("mac-2", "mac-2-pix-1"), false)
        .await
        .unwrap();
    s.enqueue("pix", "w").await.unwrap();
    assert_eq!(
        s.claim("pix", "w", "sess").await.unwrap(),
        Claim::Pod("mac-2-pix-1".into())
    );
    // Right after the claim the agent has not heard of the session: not lost.
    let early = s
        .record_heartbeat(&heartbeat("mac-2", "mac-2-pix-1"), false)
        .await
        .unwrap();
    assert!(early.is_empty());
    // Much later, ready with no session means the agent restarted and lost it.
    let url = std::env::var("HEARTH_TEST_REDIS").unwrap();
    let mut c = redis::Client::open(url)
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: () = redis::cmd("HSET")
        .arg(s.keys().pod("mac-2-pix-1"))
        .arg("leasedMs")
        .arg(1)
        .query_async(&mut c)
        .await
        .unwrap();
    let lost = s
        .record_heartbeat(&heartbeat("mac-2", "mac-2-pix-1"), false)
        .await
        .unwrap();
    assert_eq!(lost, vec!["sess".to_string()]);
}

#[tokio::test]
async fn a_session_ends_once_and_frees_its_slot_once() {
    let Some(s) = store().await else { return };
    s.set_team_limit("t2", 5).await.unwrap();
    assert!(s.reserve_team_slot("t2").await.unwrap());
    assert!(s.reserve_team_slot("t2").await.unwrap());
    let rec = hearth_core::store::SessionRecord {
        id: "e1".into(),
        team: "t2".into(),
        state: "running".into(),
        ..Default::default()
    };
    s.save_session(&rec).await.unwrap();
    use hearth_core::model::SessionState;
    assert!(s.end_session("e1", SessionState::Done, None).await.unwrap());
    assert!(
        !s.end_session("e1", SessionState::Failed, Some("again"))
            .await
            .unwrap()
    );
    assert_eq!(s.team_active("t2").await.unwrap(), 1);
    assert_eq!(s.session("e1").await.unwrap().unwrap().state, "done");
}

#[tokio::test]
async fn a_pod_that_missed_heartbeats_comes_back_when_they_resume() {
    let Some(s) = store().await else { return };
    let mut stale = pod("slow");
    stale.pool = "q".into();
    s.register_pod(&stale).await.unwrap();
    let url = std::env::var("HEARTH_TEST_REDIS").unwrap();
    let mut c = redis::Client::open(url)
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: () = redis::cmd("HSET")
        .arg(s.keys().pod("slow"))
        .arg("heartbeatMs")
        .arg(1)
        .query_async(&mut c)
        .await
        .unwrap();
    s.enqueue("q", "w").await.unwrap();
    assert_eq!(
        s.claim("q", "w", "x").await.unwrap(),
        Claim::Waiting { position: 0 }
    );
    assert_eq!(s.pod("slow").await.unwrap().unwrap().state, "stale");
    assert!(s.heartbeat_pod("slow").await.unwrap());
    assert_eq!(
        s.claim("q", "w", "x").await.unwrap(),
        Claim::Pod("slow".into())
    );
}

#[tokio::test]
async fn a_join_code_works_once_and_replaces_the_old_token() {
    use hearth_core::hosts::HostRecord;
    let Some(s) = store().await else { return };
    let rec = HostRecord {
        name: "mac-9".into(),
        created_ms: 1,
        ..Default::default()
    };
    assert!(s.create_host(&rec).await.unwrap());
    assert!(!s.create_host(&rec).await.unwrap(), "names are unique");
    let (code, _) = s.new_join_code("mac-9").await.unwrap();
    let (host, t1) = s.join_host(&code).await.unwrap().unwrap();
    assert_eq!(host, "mac-9");
    assert!(s.join_host(&code).await.unwrap().is_none(), "used up");
    let h1 = hearth_core::auth::hash_key(&t1);
    assert_eq!(
        s.host_for_host_token_hash(&h1).await.unwrap().as_deref(),
        Some("mac-9")
    );
    // Reconnecting with a new code retires the old token, and only the newest code works.
    let (stale, _) = s.new_join_code("mac-9").await.unwrap();
    let (code2, _) = s.new_join_code("mac-9").await.unwrap();
    assert!(
        s.join_host(&stale).await.unwrap().is_none(),
        "older code cancelled"
    );
    let (_, t2) = s.join_host(&code2).await.unwrap().unwrap();
    assert!(s.host_for_host_token_hash(&h1).await.unwrap().is_none());
    let h2 = hearth_core::auth::hash_key(&t2);
    assert!(s.host_for_host_token_hash(&h2).await.unwrap().is_some());
    assert!(s.host("mac-9").await.unwrap().unwrap().joined_ms.is_some());
    s.remove_host("mac-9").await.unwrap();
    assert!(s.host_for_host_token_hash(&h2).await.unwrap().is_none());
    assert!(s.host("mac-9").await.unwrap().is_none());
    assert!(s.join_host("hj_nope").await.unwrap().is_none());
}

#[tokio::test]
async fn draining_hosts_keep_devices_out_of_the_pool_and_dropped_devices_are_forgotten() {
    let Some(s) = store().await else { return };
    let mut hb = heartbeat("mac-7", "mac-7-pix-1");
    let mut second = hb.devices[0].clone();
    second.id = "mac-7-pix-2".into();
    hb.devices.push(second);
    s.record_heartbeat(&hb, true).await.unwrap();
    assert_eq!(s.pool_counts("pix").await.unwrap().ready, 0);
    assert_eq!(
        s.device("mac-7-pix-1").await.unwrap().unwrap().state,
        "draining"
    );
    s.record_heartbeat(&hb, false).await.unwrap();
    assert!(
        s.ready_pods("pix")
            .await
            .unwrap()
            .contains(&"mac-7-pix-2".to_string())
    );
    hb.devices.pop();
    s.record_heartbeat(&hb, false).await.unwrap();
    assert!(s.device("mac-7-pix-2").await.unwrap().is_none());
    assert!(
        !s.ready_pods("pix")
            .await
            .unwrap()
            .contains(&"mac-7-pix-2".to_string())
    );
    assert!(
        s.live_host_names()
            .await
            .unwrap()
            .contains(&"mac-7".to_string())
    );
    assert!(s.host_live("mac-7").await.unwrap().unwrap().heartbeat_ms > 0);
}

#[tokio::test]
async fn a_removed_managed_pool_is_no_longer_listed() {
    use hearth_core::hosts::PoolSpec;
    let Some(s) = store().await else { return };
    let spec = PoolSpec {
        name: "gone-pool".into(),
        platform: "android".into(),
        avd: Some("pixel".into()),
        ..Default::default()
    };
    s.save_managed_pool(&spec).await.unwrap();
    let mut hb = heartbeat("mac-5", "mac-5-gone-1");
    hb.devices[0].pool = "gone-pool".into();
    s.record_heartbeat(&hb, false).await.unwrap();
    assert!(
        s.device_pools()
            .await
            .unwrap()
            .iter()
            .any(|p| p.name == "gone-pool")
    );
    hb.devices.clear();
    s.record_heartbeat(&hb, false).await.unwrap();
    s.delete_managed_pool("gone-pool").await.unwrap();
    assert!(
        !s.device_pools()
            .await
            .unwrap()
            .iter()
            .any(|p| p.name == "gone-pool")
    );
}

#[tokio::test]
async fn taking_a_device_session_marks_when_its_ending_began() {
    let Some(s) = store().await else { return };
    let rec = hearth_core::store::SessionRecord {
        id: "dev-end-1".into(),
        team: "t9".into(),
        state: "running".into(),
        ..Default::default()
    };
    s.save_session(&rec).await.unwrap();
    s.touch_device_session("dev-end-1").await.unwrap();
    assert_eq!(
        s.device_session_ending_since("dev-end-1").await.unwrap(),
        None
    );
    assert!(s.take_device_session("dev-end-1").await.unwrap());
    let since = s
        .device_session_ending_since("dev-end-1")
        .await
        .unwrap()
        .expect("stamped");
    assert!(hearth_core::store::now_ms() - since < 5_000);
    // Only one gateway gets to end it.
    assert!(!s.take_device_session("dev-end-1").await.unwrap());
    // Taking a session with no record leaves nothing behind.
    s.touch_device_session("dev-end-gone").await.unwrap();
    assert!(s.take_device_session("dev-end-gone").await.unwrap());
    assert!(s.session("dev-end-gone").await.unwrap().is_none());
}
