//! Wire types of the device agent protocol and the device state machine.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Ios,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceState {
    Booting,
    Ready,
    Busy,
    Resetting,
    Failed,
    /// Leaving: the farm's plan no longer includes it. It is shut down and removed.
    Retiring,
}

/// What happened to a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    BootOk,
    BootFailed,
    Lease,
    Release,
    ResetOk,
    /// A reset failed; `attempts` counts failures in a row, including this one.
    ResetFailed {
        attempts: u32,
    },
    /// Try to bring a failed device back.
    Recover,
    /// The plan dropped this device. Only idle devices can leave; busy ones finish first.
    Retire,
}

/// Failed resets in a row after which a device is `failed`.
pub const MAX_RESET_ATTEMPTS: u32 = 2;

impl DeviceState {
    /// The state after `event`, or `None` when the event is not allowed now.
    pub fn next(self, event: Event) -> Option<DeviceState> {
        use DeviceState::*;
        match (self, event) {
            (Booting, Event::BootOk) => Some(Ready),
            (Booting, Event::BootFailed) => Some(Failed),
            (Ready, Event::Lease) => Some(Busy),
            (Busy, Event::Release) => Some(Resetting),
            (Resetting, Event::ResetOk) => Some(Ready),
            (Resetting, Event::ResetFailed { attempts }) if attempts >= MAX_RESET_ATTEMPTS => {
                Some(Failed)
            }
            (Resetting, Event::ResetFailed { .. }) => Some(Resetting),
            (Failed, Event::Recover) => Some(Resetting),
            (Booting | Ready | Failed, Event::Retire) => Some(Retiring),
            _ => None,
        }
    }
}

/// One device in a heartbeat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceReport {
    pub id: String,
    pub pool: String,
    pub platform: Platform,
    pub device_name: String,
    pub os_version: String,
    pub state: DeviceState,
    pub appium_url: String,
    pub caps: Map<String, Value>,
    pub session: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heartbeat {
    pub host: String,
    pub agent_url: String,
    pub agent_token: String,
    pub devices: Vec<DeviceReport>,
    /// What this host can run; sent now and then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<hearth_core::hosts::HostFacts>,
}

/// The gateway's answer to a heartbeat. Hosts added from the farm get their plan here.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatReply {
    #[serde(default)]
    pub managed: bool,
    #[serde(default)]
    pub draining: bool,
    #[serde(default)]
    pub plan: Vec<hearth_core::hosts::PlanGroup>,
    /// The farm's telemetry setting; older gateways send none, which means off.
    #[serde(default)]
    pub telemetry: Option<hearth_core::telemetry::Settings>,
    #[serde(default, rename = "farmId")]
    pub farm_id: Option<String>,
    /// Sessions the farm has ended that this agent still holds: its release call never arrived.
    #[serde(default)]
    pub release: Vec<ReleaseOrder>,
}

/// A session the farm ended, to give back like a `release` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseOrder {
    pub device: String,
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRef {
    pub sha256: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareRequest {
    pub session: String,
    #[serde(default)]
    pub app: Option<AppRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrepareResponse {
    pub caps: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseRequest {
    pub session: String,
}

/// Merges capability maps; later maps win.
pub fn merge_caps(layers: &[&Map<String, Value>]) -> Map<String, Value> {
    let mut out = Map::new();
    for layer in layers {
        for (k, v) in layer.iter() {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

/// True for a lowercase hex SHA-256.
pub fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn happy_path_cycle() {
        let s = DeviceState::Booting.next(Event::BootOk);
        assert_eq!(s, Some(DeviceState::Ready));
        let s = DeviceState::Ready.next(Event::Lease);
        assert_eq!(s, Some(DeviceState::Busy));
        let s = DeviceState::Busy.next(Event::Release);
        assert_eq!(s, Some(DeviceState::Resetting));
        assert_eq!(
            DeviceState::Resetting.next(Event::ResetOk),
            Some(DeviceState::Ready)
        );
    }

    #[test]
    fn second_failed_reset_fails_device() {
        let once = DeviceState::Resetting.next(Event::ResetFailed { attempts: 1 });
        assert_eq!(once, Some(DeviceState::Resetting));
        let twice = DeviceState::Resetting.next(Event::ResetFailed { attempts: 2 });
        assert_eq!(twice, Some(DeviceState::Failed));
        assert_eq!(
            DeviceState::Failed.next(Event::Recover),
            Some(DeviceState::Resetting)
        );
    }

    #[test]
    fn illegal_moves_are_refused() {
        assert_eq!(DeviceState::Busy.next(Event::Lease), None);
        assert_eq!(DeviceState::Booting.next(Event::Lease), None);
        assert_eq!(DeviceState::Ready.next(Event::Release), None);
        assert_eq!(DeviceState::Resetting.next(Event::Lease), None);
        assert_eq!(DeviceState::Failed.next(Event::Lease), None);
        assert_eq!(DeviceState::Busy.next(Event::Retire), None);
        assert_eq!(DeviceState::Resetting.next(Event::Retire), None);
        assert_eq!(DeviceState::Retiring.next(Event::Lease), None);
        assert_eq!(DeviceState::Retiring.next(Event::Recover), None);
        assert_eq!(
            DeviceState::Ready.next(Event::Retire),
            Some(DeviceState::Retiring)
        );
    }

    #[test]
    fn caps_merge_later_wins() {
        let a = json!({"platformName": "iOS", "appium:udid": "x"});
        let b = json!({"appium:udid": "y", "appium:bundleId": "b"});
        let m = merge_caps(&[
            a.as_object().expect("object"),
            b.as_object().expect("object"),
        ]);
        assert_eq!(
            Value::Object(m),
            json!({"platformName": "iOS", "appium:udid": "y", "appium:bundleId": "b"})
        );
    }

    #[test]
    fn heartbeat_serialises_in_camel_case() {
        let hb = Heartbeat {
            host: "h".into(),
            agent_url: "http://a".into(),
            agent_token: "t".into(),
            devices: vec![DeviceReport {
                id: "h-p-1".into(),
                pool: "p".into(),
                platform: Platform::Ios,
                device_name: "iPhone 17".into(),
                os_version: "27.2".into(),
                state: DeviceState::Ready,
                appium_url: "http://127.0.0.1:4723".into(),
                caps: Map::new(),
                session: None,
            }],
            facts: None,
        };
        let v = serde_json::to_value(&hb).expect("serialises");
        assert_eq!(v["agentUrl"], "http://a");
        assert_eq!(v["agentToken"], "t");
        assert_eq!(v["devices"][0]["deviceName"], "iPhone 17");
        assert_eq!(v["devices"][0]["osVersion"], "27.2");
        assert_eq!(v["devices"][0]["platform"], "ios");
        assert_eq!(v["devices"][0]["state"], "ready");
        assert_eq!(v["devices"][0]["appiumUrl"], "http://127.0.0.1:4723");
        assert!(v["devices"][0]["session"].is_null());
    }

    #[test]
    fn prepare_request_app_is_optional() {
        let r: PrepareRequest = serde_json::from_str(r#"{"session":"s1"}"#).expect("parses");
        assert_eq!(r.app, None);
        let r: PrepareRequest =
            serde_json::from_str(r#"{"session":"s1","app":null}"#).expect("parses");
        assert_eq!(r.app, None);
    }

    #[test]
    fn sha_check() {
        assert!(is_sha256(&"a".repeat(64)));
        assert!(!is_sha256(&"A".repeat(64)));
        assert!(!is_sha256("../etc/passwd"));
    }
}
