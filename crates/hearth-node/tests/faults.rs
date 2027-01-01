//! What the node makes of browsers and drivers that crash, hang or refuse to stop, and of a farm
//! that does not take its files. The session must always end, and say how it really ended.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Driver, Farm1, start, start_devtools, start_driver};
use reqwest::Method;
use serde_json::{Value, json};
use tokio::sync::Notify;

/// A driver gets 10 seconds to close its browser; the rest is slack for a busy machine.
const HUNG: Duration = Duration::from_secs(15);
const QUICK: Duration = Duration::from_secs(5);

async fn webdriver(driver: Driver, extra: &[&str]) -> Farm1 {
    let farm = start("webdriver", start_driver(driver).await, "", extra).await;
    farm.new_webdriver_session().await;
    farm
}

// ---- a driver that never answers ----

#[tokio::test]
async fn stop_ends_a_session_whose_driver_hangs() {
    let farm = webdriver(Driver::HUNG, &[]).await;
    let asked = Instant::now();
    let resp = farm.request(Method::POST, "/stop").send().await.unwrap();
    assert_eq!(resp.status(), 202);
    assert!(asked.elapsed() < QUICK, "the gateway waits for this answer");
    assert_eq!(farm.outcome(HUNG).await["error"], "stopped by a user");
}

#[tokio::test]
async fn the_time_limit_ends_a_session_whose_driver_hangs() {
    let farm = webdriver(Driver::HUNG, &["--max-session-secs=1"]).await;
    let end = farm.outcome(HUNG + Duration::from_secs(1)).await;
    assert_eq!(end["error"], "max duration reached");
}

#[tokio::test]
async fn an_idle_session_whose_driver_hangs_ends_and_the_pod_keeps_reporting() {
    let farm = webdriver(Driver::HUNG, &["--idle-timeout-secs=1"]).await;
    let end = farm.outcome(HUNG + Duration::from_secs(4)).await;
    assert_eq!(end["error"], "ended after no command for too long");
    let beats = farm.gateway.beats.lock().unwrap().clone();
    let longest = beats.windows(2).map(|w| w[1] - w[0]).max().unwrap();
    assert!(longest < QUICK, "no heartbeat for {longest:?}");
}

#[tokio::test]
async fn quit_ends_the_session_even_if_the_client_stops_waiting() {
    let farm = webdriver(Driver::HUNG, &[]).await;
    let quit = farm
        .request(Method::DELETE, "/wd/session/s1")
        .timeout(Duration::from_millis(500))
        .send()
        .await;
    assert!(quit.unwrap_err().is_timeout());
    assert_eq!(farm.outcome(HUNG).await["error"], Value::Null);
}

#[tokio::test]
async fn quit_succeeds_for_a_client_that_waits() {
    let farm = webdriver(Driver::HUNG, &[]).await;
    let quit = farm.request(Method::DELETE, "/wd/session/s1").send();
    let resp = tokio::time::timeout(HUNG, quit).await.unwrap().unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.json::<Value>().await.unwrap(), json!({"value": null}));
    assert_eq!(farm.outcome(QUICK).await["error"], Value::Null);
}

#[tokio::test]
async fn the_pod_exits_while_a_command_hangs() {
    let farm = webdriver(Driver::HUNG, &[]).await;
    let hang = farm.request(Method::GET, "/wd/session/s1/hang").send();
    let hang = tokio::spawn(hang);
    tokio::time::sleep(Duration::from_millis(300)).await;
    farm.request(Method::POST, "/stop").send().await.unwrap();
    farm.outcome(HUNG).await;
    let exit = tokio::time::timeout(HUNG, farm.served).await;
    exit.expect("the pod stays").unwrap().unwrap();
    hang.abort();
}

#[tokio::test]
async fn quit_of_a_healthy_session_is_quick() {
    let farm = webdriver(Driver::default(), &[]).await;
    let resp = farm
        .request(Method::DELETE, "/wd/session/s1")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(farm.outcome(QUICK).await, json!({"error": null}));
}

#[tokio::test]
async fn a_session_stopped_while_its_driver_starts_never_runs() {
    let slow = Driver {
        start: Duration::from_secs(1),
        ..Default::default()
    };
    let farm = start("webdriver", start_driver(slow).await, "", &[]).await;
    let stop = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let resp = farm.request(Method::POST, "/stop").send().await.unwrap();
        assert_eq!(resp.status(), 202);
    };
    let ((status, body), ()) = tokio::join!(farm.ask_for_webdriver(), stop);
    assert_eq!(status, 500, "{body}");
    assert_eq!(body["value"]["error"], "session not created");
    assert_eq!(farm.outcome(QUICK).await["error"], "stopped by a user");
    assert_eq!(*farm.gateway.running.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_quit_while_the_time_limit_ends_the_session_does_not_hide_it() {
    // The client's next command fails, because its browser is closing, and its clean-up quits.
    let slow = Driver {
        end: Duration::from_secs(2),
        ..Default::default()
    };
    let farm = webdriver(slow, &["--max-session-secs=1"]).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let quit = farm.request(Method::DELETE, "/wd/session/s1").send();
    let quit = tokio::spawn(quit);
    assert_eq!(farm.outcome(HUNG).await["error"], "max duration reached");
    quit.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_stop_while_the_client_quits_does_not_fail_the_session() {
    let slow = Driver {
        end: Duration::from_secs(1),
        ..Default::default()
    };
    let farm = webdriver(slow, &[]).await;
    let quit = farm.request(Method::DELETE, "/wd/session/s1").send();
    let quit = tokio::spawn(quit);
    tokio::time::sleep(Duration::from_millis(300)).await;
    farm.request(Method::POST, "/stop").send().await.unwrap();
    assert_eq!(farm.outcome(HUNG).await["error"], Value::Null);
    quit.await.unwrap().unwrap();
}

// ---- a browser that dies ----

/// A Chromium that opens its debugging port and then does `then`.
async fn cdp(then: &str, dies: &Arc<Notify>) -> Farm1 {
    let port = start_devtools(dies.clone()).await;
    let open =
        format!("printf '{port}\\n/devtools/browser/x\\n' > \"$profile/DevToolsActivePort\"");
    start("playwright", port, &format!("{open}\n{then}\n"), &[]).await
}

#[tokio::test]
async fn a_crashed_browser_fails_the_session() {
    let dies = Arc::new(Notify::new());
    let farm = cdp(
        "echo '[1:1:0101/1.1:FATAL:gpu.cc(7)] GPU process is gone' >&2; sleep 1; kill -SEGV $$",
        &dies,
    )
    .await;
    let (_client, head) = farm.connect_cdp().await;
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    dies.notify_waiters();
    assert_eq!(
        farm.outcome(Duration::from_secs(10)).await["error"],
        "browser exited unexpectedly (signal 11): GPU process is gone"
    );
}

#[tokio::test]
async fn a_dead_browser_ends_the_session_even_if_its_connection_stays() {
    let farm = cdp("sleep 1; exit 3", &Arc::new(Notify::new())).await;
    let _client = farm.connect_cdp().await;
    assert_eq!(
        farm.outcome(Duration::from_secs(12)).await["error"],
        "browser exited unexpectedly (exit code 3)"
    );
}

#[tokio::test]
async fn a_browser_the_client_closed_is_no_failure() {
    // `Browser.close`: the browser exits with 0 before the client disconnects.
    let farm = cdp("sleep 1; exit 0", &Arc::new(Notify::new())).await;
    let (client, _) = farm.connect_cdp().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    drop(client);
    assert_eq!(farm.outcome(QUICK).await, json!({"error": null}));
}

#[tokio::test]
async fn a_client_that_disconnects_is_no_failure() {
    let farm = cdp("exec sleep 60", &Arc::new(Notify::new())).await;
    let (client, _) = farm.connect_cdp().await;
    drop(client);
    assert_eq!(farm.outcome(QUICK).await, json!({"error": null}));
}

#[tokio::test]
async fn stopping_a_cdp_session_is_not_a_crash() {
    let farm = cdp("exec sleep 60", &Arc::new(Notify::new())).await;
    let _client = farm.connect_cdp().await;
    farm.request(Method::POST, "/stop").send().await.unwrap();
    assert_eq!(farm.outcome(QUICK).await["error"], "stopped by a user");
}

#[tokio::test]
async fn a_talkative_browser_is_not_held_up() {
    // Far more than a pipe holds: the browser would block if nobody read it.
    let noise = "i=0; while [ $i -lt 3000 ]; do printf '%0200d\\n' $i >&2; i=$((i+1)); done";
    let farm = cdp(
        &format!("{noise}; sleep 0.2; exit 4"),
        &Arc::new(Notify::new()),
    )
    .await;
    let _client = farm.connect_cdp().await;
    let end = farm.outcome(Duration::from_secs(12)).await;
    assert_eq!(end["error"], "browser exited unexpectedly (exit code 4)");
}

// ---- a browser that does not start ----

async fn fails_to_start(script: &str) -> String {
    let farm = start("playwright", 1, script, &[]).await;
    let asked = Instant::now();
    let (_client, head) = farm.connect_cdp().await;
    assert!(head.starts_with("HTTP/1.1 502"), "{head}");
    assert!(asked.elapsed() < QUICK, "waited for a browser that is gone");
    let end = farm.outcome(QUICK).await;
    end["error"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_browser_that_crashes_on_start_says_why() {
    let error = fails_to_start(
        "echo '[7:7:0101/10.1:ERROR:ozone_platform_x11.cc(250)] Missing X server or $DISPLAY' >&2
         echo '[7:7:0101/10.1:FATAL:aura/env.cc(257)] The platform failed to initialize.  Exiting.' >&2
         echo '#0 0x5581 base::debug::CollectStackTrace()' >&2
         kill -TRAP $$",
    )
    .await;
    assert_eq!(
        error,
        "Chromium did not start (signal 5): The platform failed to initialize.  Exiting."
    );
}

#[tokio::test]
async fn a_missing_library_is_named() {
    let why =
        "chrome: error while loading shared libraries: libnss3.so: cannot open shared object file";
    let error = fails_to_start(&format!("echo '{why}' >&2; exit 127")).await;
    assert_eq!(
        error,
        format!("Chromium did not start (exit code 127): {why}")
    );
}

#[tokio::test]
async fn a_browser_that_ends_before_the_client_is_connected_says_why() {
    // Nothing listens on port 1.
    let error = fails_to_start(
        "printf '1\\n/devtools/browser/x\\n' > \"$profile/DevToolsActivePort\"
         sleep 0.15
         echo '[7:7:0101/10.1:FATAL:gpu.cc(7)] GPU process is gone' >&2
         kill -TRAP $$",
    )
    .await;
    assert_eq!(
        error,
        "Chromium did not start (signal 5): GPU process is gone"
    );
}

#[tokio::test]
async fn a_client_that_leaves_while_the_browser_starts_does_not_keep_the_pod() {
    let port = start_devtools(Arc::new(Notify::new())).await;
    let slow = format!(
        "sleep 1; printf '{port}\\n/devtools/browser/x\\n' > \"$profile/DevToolsActivePort\"; exec sleep 60"
    );
    let farm = start("playwright", port, &slow, &[]).await;
    let client = farm.ask_for_cdp().await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    drop(client);
    farm.outcome(Duration::from_secs(10)).await;
}

// ---- a farm that does not take the files ----

fn broken() -> (u16, Value) {
    (
        500,
        json!({"error": {"code": "internal", "message": "something went wrong on the farm"}}),
    )
}

async fn end_with(refusals: Vec<(u16, Value)>) -> (Farm1, Value) {
    let farm = webdriver(Driver::default(), &[]).await;
    farm.leave_artifact("video.mp4", "frames");
    farm.gateway.refusals.lock().unwrap().extend(refusals);
    let quit = farm.request(Method::DELETE, "/wd/session/s1").send();
    assert_eq!(quit.await.unwrap().status(), 200);
    let end = farm.outcome(Duration::from_secs(15)).await;
    (farm, end)
}

#[tokio::test]
async fn an_upload_that_fails_twice_is_still_kept() {
    let (farm, end) = end_with(vec![broken(), broken()]).await;
    assert_eq!(end, json!({"error": null}));
    assert_eq!(*farm.gateway.stored.lock().unwrap(), ["video.mp4=frames"]);
}

#[tokio::test]
async fn a_lost_video_is_reported_and_the_session_is_still_done() {
    let (farm, end) = end_with(vec![broken(); 9]).await;
    assert_eq!(end["error"], Value::Null);
    assert_eq!(
        end["artifactError"],
        "video.mp4 was not saved: something went wrong on the farm (500)"
    );
    assert_eq!(*farm.gateway.uploads.lock().unwrap(), 3);
}

#[tokio::test]
async fn a_farm_without_storage_is_not_a_failure() {
    let none =
        json!({"error": {"code": "no_storage", "message": "the farm has no artifact storage"}});
    let (farm, end) = end_with(vec![(503, none); 9]).await;
    assert_eq!(end, json!({"error": null}));
    assert_eq!(*farm.gateway.uploads.lock().unwrap(), 1);
}
