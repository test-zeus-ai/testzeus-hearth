//! A host added from the farm: the agent builds and removes devices to follow the plan the
//! gateway sends back with each heartbeat, never removes a busy device, and stops its devices
//! when the farm no longer knows it.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use common::{FakeDevice, serve};
use hearth_agent::agent::{Agent, AgentOptions, DeviceFactory};
use hearth_agent::config::{PlannedDevice, PortBases};
use hearth_agent::device::Device;
use hearth_agent::gateway::Gateway;
use hearth_agent::model::{Heartbeat, PrepareRequest};
use hearth_core::hosts::HostFacts;
use serde_json::{Value, json};

#[derive(Default)]
struct Farm {
    plan: Mutex<Value>,
    revoked: Mutex<bool>,
    last: Mutex<Option<Heartbeat>>,
    facts_seen: Mutex<bool>,
}

async fn heartbeat(State(f): State<Arc<Farm>>, axum::Json(hb): axum::Json<Heartbeat>) -> Response {
    if *f.revoked.lock().unwrap() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if hb.facts.is_some() {
        *f.facts_seen.lock().unwrap() = true;
    }
    *f.last.lock().unwrap() = Some(hb);
    let plan = f.plan.lock().unwrap().clone();
    axum::Json(json!({"ok": true, "managed": true, "plan": plan})).into_response()
}

struct Builder {
    built: Mutex<Vec<(String, u16)>>,
    devices: Mutex<Vec<Arc<FakeDevice>>>,
}

#[async_trait]
impl DeviceFactory for Builder {
    async fn build(&self, planned: &PlannedDevice) -> Result<Arc<dyn Device>> {
        self.built
            .lock()
            .unwrap()
            .push((planned.id.clone(), planned.ports.appium));
        let d = FakeDevice::in_pool(&planned.id, &planned.group.pool);
        self.devices.lock().unwrap().push(d.clone());
        Ok(d)
    }
    async fn facts(&self) -> HostFacts {
        HostFacts {
            os: "macos".into(),
            cpus: 10,
            memory_mb: 32 * 1024,
            ..Default::default()
        }
    }
}

fn plan(count: u16) -> Value {
    json!([{"pool": "phones", "platform": "android", "avd": "pixel", "count": count}])
}

async fn ids_in_state(farm: &Farm, state: &str) -> Vec<String> {
    farm.last
        .lock()
        .unwrap()
        .as_ref()
        .map(|hb| {
            let v = serde_json::to_value(hb).unwrap();
            v["devices"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| d["state"] == state)
                .map(|d| d["id"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

async fn wait_for(farm: &Farm, state: &str, mut want: Vec<&str>) {
    want.sort();
    for _ in 0..200 {
        let mut got = ids_in_state(farm, state).await;
        got.sort();
        let total = farm
            .last
            .lock()
            .unwrap()
            .as_ref()
            .map_or(0, |hb| hb.devices.len());
        if got == want && total == want.len() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "expected {want:?} {state}; last heartbeat: {:?}",
        farm.last.lock().unwrap()
    );
}

#[tokio::test]
async fn the_agent_follows_the_farms_plan() {
    let farm = Arc::new(Farm::default());
    *farm.plan.lock().unwrap() = plan(2);
    let url = serve(
        Router::new()
            .route("/internal/agent/heartbeat", post(heartbeat))
            .with_state(farm.clone()),
    )
    .await;
    let work = tempfile::tempdir().unwrap();
    let builder = Arc::new(Builder {
        built: Mutex::new(Vec::new()),
        devices: Mutex::new(Vec::new()),
    });
    let agent = Agent::managed(
        AgentOptions {
            host: "mac-3".into(),
            agent_url: "http://10.0.0.3:4800".into(),
            work_dir: work.path().to_path_buf(),
            heartbeat: Duration::from_millis(50),
            app_cache_entries: 1,
            recover_every: Duration::from_secs(60),
        },
        Gateway::new(&url, "t").unwrap(),
        builder.clone(),
        PortBases::default(),
    );
    agent.start();

    // Two devices appear, numbered and with their own ports.
    wait_for(&farm, "ready", vec!["mac-3-phones-1", "mac-3-phones-2"]).await;
    let mut ports: Vec<u16> = builder.built.lock().unwrap().iter().map(|b| b.1).collect();
    ports.sort();
    assert_eq!(ports, vec![4723, 4724]);
    assert!(*farm.facts_seen.lock().unwrap(), "facts are reported");

    // One goes away when the plan shrinks: the highest number.
    *farm.plan.lock().unwrap() = plan(1);
    wait_for(&farm, "ready", vec!["mac-3-phones-1"]).await;

    // A busy device is not taken away; it leaves once its session ends.
    agent
        .prepare(
            "mac-3-phones-1",
            PrepareRequest {
                session: "s1".into(),
                app: None,
            },
        )
        .await
        .unwrap();
    *farm.plan.lock().unwrap() = plan(0);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(ids_in_state(&farm, "busy").await, vec!["mac-3-phones-1"]);
    agent.release("mac-3-phones-1", "s1").await.unwrap();
    wait_for(&farm, "ready", vec![]).await;

    // Growing again reuses the free number and port.
    *farm.plan.lock().unwrap() = plan(1);
    wait_for(&farm, "ready", vec!["mac-3-phones-1"]).await;
    assert_eq!(builder.built.lock().unwrap().last().unwrap().1, 4723);

    // Removed from the farm: devices are stopped after a few refused heartbeats.
    *farm.revoked.lock().unwrap() = true;
    for _ in 0..100 {
        if agent.slots().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(agent.slots().is_empty());
    let last = builder.devices.lock().unwrap().last().unwrap().clone();
    assert!(last.calls().contains(&"shutdown".to_string()));
}
