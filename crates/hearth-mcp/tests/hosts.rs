//! Host tools over the real protocol against a fake farm.

mod common;

use common::farm::{self, Farm, KEY};
use common::{Client, is_error, json_of, text_of};
use serde_json::json;

#[tokio::test]
async fn hosts_are_listed_and_shown() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let list = json_of(&c.call("hosts_list", json!({})).await);
    assert_eq!(list[0]["name"], "mac-1");
    let one = json_of(&c.call("host_show", json!({"name": "mac-1"})).await);
    assert_eq!(one["capacity"], 6);
    let missing = c.call("host_show", json!({"name": "missing"})).await;
    assert!(is_error(&missing));
    assert!(text_of(&missing).contains("no such host"));
    let bad = c.call("host_show", json!({"name": "../me"})).await;
    assert!(is_error(&bad));
    assert!(
        farm.matching("GET", "/me").is_empty(),
        "bad names never reach the farm"
    );
}

#[tokio::test]
async fn adding_a_host_answers_the_join_command() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let added = json_of(
        &c.call("host_add", json!({"name": "mac-2", "like": "mac-1"}))
            .await,
    );
    assert_eq!(
        added["joinCommand"],
        format!("curl -fsSL {url}/join.sh | sh -s -- {url} hj_test")
    );
    let sent = farm.matching("POST", "/api/hosts");
    assert_eq!(sent[0].body, json!({"name": "mac-2", "like": "mac-1"}));
}

#[tokio::test]
async fn plans_are_sent_in_the_api_shape_and_refusals_explained() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    let devices = json!([
        {"platform": "ios", "device_type": "iPhone 17", "runtime": "iOS 27.2", "count": 2},
        {"platform": "android", "avd": "Pixel_8_API_35", "count": 1}
    ]);
    let ok = c
        .call(
            "host_set_plan",
            json!({"name": "mac-1", "devices": devices}),
        )
        .await;
    assert!(!is_error(&ok), "{ok}");
    let sent = farm.matching("PUT", "/api/hosts/mac-1/plan");
    assert_eq!(sent[0].body["devices"][0]["deviceType"], "iPhone 17");
    assert_eq!(sent[0].body["devices"][1]["avd"], "Pixel_8_API_35");
    let big = c
        .call(
            "host_set_plan",
            json!({"name": "mac-1", "devices": [{"pool": "iphone-17-ios-27-2", "count": 9}]}),
        )
        .await;
    assert!(is_error(&big));
    assert!(text_of(&big).contains("plan_does_not_fit"));
}

#[tokio::test]
async fn drain_resume_and_remove_with_confirmation() {
    let farm = Farm::default();
    let url = farm::start(farm.clone()).await;
    let (mut c, _) = Client::ready(&url, KEY).await;
    assert!(!is_error(
        &c.call("host_drain", json!({"name": "mac-1"})).await
    ));
    assert!(!is_error(
        &c.call("host_resume", json!({"name": "mac-1"})).await
    ));
    let unconfirmed = c.call("host_remove", json!({"name": "mac-1"})).await;
    assert!(is_error(&unconfirmed));
    assert!(text_of(&unconfirmed).contains("confirm: true"));
    assert!(farm.matching("DELETE", "/api/hosts/mac-1").is_empty());
    let removed = json_of(
        &c.call("host_remove", json!({"name": "mac-1", "confirm": true}))
            .await,
    );
    assert_eq!(removed["removed"], "mac-1");
    assert_eq!(farm.matching("POST", "/api/hosts/mac-1/drain").len(), 1);
}
