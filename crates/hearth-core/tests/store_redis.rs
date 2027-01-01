//! Runs the Lua scripts against a real Redis. Set `HEARTH_TEST_REDIS=redis://127.0.0.1:6379`.

use hearth_core::auth::random_token;
use hearth_core::model::SessionState;
use hearth_core::store::{Claim, Notice, PodInfo, Store};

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
    s.enqueue("p", "t", "w1").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    s.enqueue("p", "t", "w2").await.unwrap();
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
    s.enqueue("p", "t", "ghost").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    s.enqueue("p", "t", "here").await.unwrap();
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
    s.enqueue("p", "t", "w").await.unwrap();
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
    s.enqueue("pix", "t", "w").await.unwrap();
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
async fn a_session_that_ended_while_it_started_stays_ended() {
    let Some(s) = store().await else { return };
    for id in ["q1", "q2"] {
        let rec = hearth_core::store::SessionRecord {
            id: id.into(),
            team: "t".into(),
            state: SessionState::Queued.as_str().into(),
            ..Default::default()
        };
        s.save_session(&rec).await.unwrap();
    }
    assert!(s.start_session("q1", Some("appium-1")).await.unwrap());
    let q1 = s.session("q1").await.unwrap().unwrap();
    assert_eq!(q1.state, "running");
    assert!(q1.started_ms.is_some());
    let upstream = s.session_field("q1", "upstream").await.unwrap();
    assert_eq!(upstream.as_deref(), Some("appium-1"));

    let stopped = Some("stopped by a user");
    s.end_session("q2", SessionState::Failed, stopped)
        .await
        .unwrap();
    assert!(!s.start_session("q2", None).await.unwrap());
    let q2 = s.session("q2").await.unwrap().unwrap();
    assert_eq!(
        (q2.state.as_str(), q2.error.as_deref()),
        ("failed", stopped)
    );
    assert!(!s.start_session("gone", None).await.unwrap());
    assert_eq!(s.session("gone").await.unwrap(), None);
}

#[tokio::test]
async fn lost_files_are_noted_without_changing_the_outcome() {
    let Some(s) = store().await else { return };
    let rec = hearth_core::store::SessionRecord {
        id: "f1".into(),
        team: "t".into(),
        state: SessionState::Running.as_str().into(),
        ..Default::default()
    };
    s.save_session(&rec).await.unwrap();
    s.set_artifact_error("f1", &"x".repeat(900)).await.unwrap();
    s.end_session("f1", SessionState::Done, None).await.unwrap();
    // A device's files come after the session ended.
    s.set_artifact_error("f1", "video.mp4 was not saved")
        .await
        .unwrap();
    let got = s.session("f1").await.unwrap().unwrap();
    assert_eq!(got.state, "done");
    assert_eq!(got.error, None);
    assert_eq!(
        got.artifact_error.as_deref(),
        Some("video.mp4 was not saved")
    );

    // A record that expired is not brought back.
    s.set_artifact_error("gone", "lost").await.unwrap();
    assert_eq!(s.session("gone").await.unwrap(), None);
    let left: bool = redis::cmd("EXISTS")
        .arg(s.keys().session("gone"))
        .query_async(&mut raw().await)
        .await
        .unwrap();
    assert!(!left);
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
    s.enqueue("q", "t", "w").await.unwrap();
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

async fn raw() -> redis::aio::MultiplexedConnection {
    redis::Client::open(std::env::var("HEARTH_TEST_REDIS").unwrap())
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap()
}

/// Queues `w0`, `w1`, ... in that order and registers `pods` pods in pool `p`.
async fn queue_and_pods(s: &Store, waiters: usize, pods: usize) {
    for i in 0..waiters {
        s.enqueue("p", "t", &format!("w{i}")).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    }
    for i in 0..pods {
        s.register_pod(&pod(&format!("pod{i}"))).await.unwrap();
    }
}

#[tokio::test]
async fn a_burst_with_enough_pods_is_served_at_once_in_any_order() {
    let Some(s) = store().await else { return };
    queue_and_pods(&s, 8, 8).await;
    let mut got = std::collections::HashSet::new();
    // The last in line asks first: there is a pod for everyone, so nobody has to wait a turn.
    for i in (0..8).rev() {
        let w = format!("w{i}");
        match s.claim("p", &w, &w).await.unwrap() {
            Claim::Pod(p) => assert!(got.insert(p), "a pod was handed out twice"),
            other => panic!("{w} should have a pod, got {other:?}"),
        }
    }
    let c = s.pool_counts("p").await.unwrap();
    assert_eq!((c.ready, c.leased, c.queued), (0, 8, 0));
}

#[tokio::test]
async fn far_back_in_a_long_queue_waits_until_it_moves_up() {
    let Some(s) = store().await else { return };
    queue_and_pods(&s, 52, 52).await;
    let claim = async |w: &str| s.claim("p", w, w).await.unwrap();
    assert_eq!(claim("w50").await, Claim::Waiting { position: 50 });
    assert!(matches!(claim("w49").await, Claim::Pod(_)));
    assert!(matches!(claim("w50").await, Claim::Pod(_)));
}

#[tokio::test]
async fn a_shortage_still_serves_the_oldest_first() {
    let Some(s) = store().await else { return };
    queue_and_pods(&s, 4, 2).await;
    let claim = async |w: &str| s.claim("p", w, w).await.unwrap();
    // Two pods for four waiters: they belong to w0 and w1, whoever asks first.
    assert_eq!(claim("w3").await, Claim::Waiting { position: 3 });
    assert_eq!(claim("w2").await, Claim::Waiting { position: 2 });
    assert!(matches!(claim("w1").await, Claim::Pod(_)));
    assert_eq!(claim("w2").await, Claim::Waiting { position: 1 });
    assert!(matches!(claim("w0").await, Claim::Pod(_)));
    assert_eq!(claim("w3").await, Claim::Waiting { position: 1 });
    assert_eq!(claim("w2").await, Claim::Waiting { position: 0 });
}

#[tokio::test]
async fn silent_pods_do_not_count_as_enough_for_everyone() {
    let Some(s) = store().await else { return };
    queue_and_pods(&s, 2, 2).await;
    let _: () = redis::cmd("HSET")
        .arg(s.keys().pod("pod0"))
        .arg("heartbeatMs")
        .arg(1)
        .query_async(&mut raw().await)
        .await
        .unwrap();
    // One of the two pods is silent, so the live one is the older waiter's.
    assert_eq!(
        s.claim("p", "w1", "w1").await.unwrap(),
        Claim::Waiting { position: 1 }
    );
    assert_eq!(s.pod("pod0").await.unwrap().unwrap().state, "stale");
    assert_eq!(
        s.claim("p", "w0", "w0").await.unwrap(),
        Claim::Pod("pod1".into())
    );
    // It is handed out again once it reports.
    assert!(s.heartbeat_pod("pod0").await.unwrap());
    assert_eq!(
        s.claim("p", "w1", "w1").await.unwrap(),
        Claim::Pod("pod0".into())
    );
}

#[tokio::test]
async fn asking_for_a_pod_keeps_the_place_in_the_queue() {
    let Some(s) = store().await else { return };
    queue_and_pods(&s, 2, 0).await;
    let mut c = raw().await;
    for w in ["w0", "w1"] {
        let _: () = redis::cmd("PEXPIRE")
            .arg(s.keys().waiter(w))
            .arg(200)
            .query_async(&mut c)
            .await
            .unwrap();
        s.claim("p", w, w).await.unwrap();
        let ttl: i64 = redis::cmd("PTTL")
            .arg(s.keys().waiter(w))
            .query_async(&mut c)
            .await
            .unwrap();
        assert!(ttl > 1_000, "{w}: {ttl} ms left");
    }
}

#[tokio::test]
async fn pruning_drops_only_waiters_that_went_away() {
    let Some(s) = store().await else { return };
    s.prune_queue("p").await.unwrap();
    queue_and_pods(&s, 3, 0).await;
    let _: () = redis::cmd("DEL")
        .arg(s.keys().waiter("w1"))
        .query_async(&mut raw().await)
        .await
        .unwrap();
    s.prune_queue("p").await.unwrap();
    assert_eq!(s.pool_counts("p").await.unwrap().queued, 2);
    assert_eq!(
        s.claim("p", "w2", "w2").await.unwrap(),
        Claim::Waiting { position: 1 }
    );
}

#[tokio::test]
async fn demand_of_many_pools_matches_each_pool() {
    let Some(s) = store().await else { return };
    assert!(s.pool_demands(&[]).await.unwrap().is_empty());
    let before = hearth_core::store::now_ms();
    queue_and_pods(&s, 2, 1).await;
    let d = s.pool_demands(&["empty", "p"]).await.unwrap();
    assert_eq!(d.len(), 2);
    assert_eq!(d[0], Default::default());
    assert_eq!(d[1].counts, s.pool_counts("p").await.unwrap());
    let oldest = d[1].oldest_waiter_ms.unwrap();
    assert!((before..before + 5_000).contains(&oldest));
}

#[tokio::test]
async fn sessions_are_listed_newest_first_in_pages() {
    let Some(s) = store().await else { return };
    assert!(s.team_sessions("t", 10).await.unwrap().is_empty());
    let now = hearth_core::store::now_ms();
    for i in 0..5u64 {
        let rec = hearth_core::store::SessionRecord {
            id: format!("s{i}"),
            team: "t".into(),
            created_ms: now + i,
            ..Default::default()
        };
        s.save_session(&rec).await.unwrap();
    }
    // A listed session whose record is gone is left out.
    let _: () = redis::cmd("DEL")
        .arg(s.keys().session("s3"))
        .query_async(&mut raw().await)
        .await
        .unwrap();
    let ids = async |offset, count| -> Vec<String> {
        let page = s.team_sessions_page("t", offset, count).await.unwrap();
        page.into_iter().map(|r| r.id).collect()
    };
    assert_eq!(ids(0, 10).await, ["s4", "s2", "s1", "s0"]);
    assert_eq!(ids(2, 2).await, ["s2", "s1"]);
}

#[tokio::test]
async fn reading_many_devices_skips_pods_and_missing_records() {
    let Some(s) = store().await else { return };
    s.record_heartbeat(&heartbeat("mac-3", "mac-3-pix-1"), false)
        .await
        .unwrap();
    s.register_pod(&pod("a-browser")).await.unwrap();
    let ids = ["gone", "a-browser", "mac-3-pix-1"].map(String::from);
    let found = s.devices(&ids).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        Some(&found[0]),
        s.device("mac-3-pix-1").await.unwrap().as_ref()
    );
    assert!(s.devices(&[]).await.unwrap().is_empty());
    // Fresh devices stay ready; silent ones leave the ready set.
    assert_eq!(s.sweep_silent_devices("pix", 15_000).await.unwrap(), 0);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(s.sweep_silent_devices("pix", 1).await.unwrap(), 1);
    assert_eq!(s.pool_counts("pix").await.unwrap().ready, 0);
    assert_eq!(s.sweep_silent_devices("pix", 1).await.unwrap(), 0);
}

fn notice<'a>(team: &'a str, id: &'a str, sessions: u64) -> Notice<'a> {
    Notice {
        team,
        id,
        sessions,
        ttl_ms: 60_000,
        team_cap: 10,
        pool_cap: 10,
        other_pools: &[],
    }
}

async fn expected(s: &Store) -> u64 {
    s.pool_demands(&["p"]).await.unwrap()[0].expected
}

#[tokio::test]
async fn announced_sessions_count_down_as_the_team_arrives() {
    let Some(s) = store().await else { return };
    assert_eq!(
        s.expect_sessions("p", &notice("a", "run", 3))
            .await
            .unwrap(),
        3
    );
    assert_eq!(expected(&s).await, 3);
    // Another team's session is not the one announced.
    s.enqueue("p", "b", "w").await.unwrap();
    assert_eq!(expected(&s).await, 3);
    for (i, left) in [2, 1, 0, 0].into_iter().enumerate() {
        s.enqueue("p", "a", &format!("w{i}")).await.unwrap();
        assert_eq!(expected(&s).await, left);
    }
    assert_eq!(s.pool_counts("p").await.unwrap().queued, 5);
}

#[tokio::test]
async fn a_notice_with_the_same_id_replaces_only_its_teams() {
    let Some(s) = store().await else { return };
    for (team, id, n) in [("a", "run", 3), ("a", "run2", 1), ("b", "run", 2)] {
        s.expect_sessions("p", &notice(team, id, n)).await.unwrap();
    }
    assert_eq!(expected(&s).await, 6);
    s.expect_sessions("p", &notice("a", "run", 1))
        .await
        .unwrap();
    assert_eq!(expected(&s).await, 4);
    // None: withdrawn.
    s.expect_sessions("p", &notice("a", "run", 0))
        .await
        .unwrap();
    assert_eq!(expected(&s).await, 3);
}

#[tokio::test]
async fn notices_stay_within_the_teams_and_the_pools_limits() {
    let Some(s) = store().await else { return };
    let capped = |team, id, sessions, team_cap| Notice {
        team_cap,
        ..notice(team, id, sessions)
    };
    let ask = async |n: Notice<'_>| s.expect_sessions("p", &n).await.unwrap();
    assert_eq!(ask(capped("a", "1", 5, 2)).await, 2);
    // A second notice does not get around the team's limit.
    assert_eq!(ask(capped("a", "2", 5, 2)).await, 0);
    assert_eq!(ask(capped("b", "1", 50, 50)).await, 8);
    assert_eq!(expected(&s).await, 10);
    // Nor does a notice for another pool.
    let elsewhere = async |team, team_cap| {
        let n = Notice {
            other_pools: &["p"],
            ..capped(team, "1", 5, team_cap)
        };
        s.expect_sessions("q", &n).await.unwrap()
    };
    assert_eq!(elsewhere("a", 3).await, 1);
    assert_eq!(elsewhere("c", 3).await, 3);
}

#[tokio::test]
async fn a_notice_runs_out() {
    let Some(s) = store().await else { return };
    let short = Notice {
        ttl_ms: 1000,
        ..notice("a", "short", 2)
    };
    s.expect_sessions("p", &notice("a", "long", 1))
        .await
        .unwrap();
    s.expect_sessions("p", &short).await.unwrap();
    assert_eq!(expected(&s).await, 3);
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    assert_eq!(expected(&s).await, 1);
}
