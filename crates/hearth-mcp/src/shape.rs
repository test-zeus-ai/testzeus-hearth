//! Turns the farm's JSON answers into the compact shapes the tools return.

use serde_json::{Map, Value, json};

/// `farm_status`: the team, its usage and every pool's capacity.
pub fn status(me: &Value, pools: &Value) -> Value {
    let limit = me.get("maxSessions").and_then(Value::as_u64).unwrap_or(0);
    let pools: Vec<Value> = pools
        .as_array()
        .map(|ps| ps.iter().map(pool).collect())
        .unwrap_or_default();
    json!({
        "team": me.get("team"),
        "running": me.get("activeSessions"),
        "limit": if limit == 0 { json!("none") } else { json!(limit) },
        "pools": pools,
    })
}

fn pool(p: &Value) -> Value {
    let mut out = Map::new();
    for (from, to) in [
        ("name", "name"),
        ("kind", "kind"),
        ("engine", "engine"),
        ("platform", "platform"),
        ("deviceName", "device"),
        ("osVersion", "os"),
        ("protocol", "protocol"),
        ("playwrightVersion", "playwright"),
        ("ready", "ready"),
        ("leased", "busy"),
        ("queued", "queued"),
        ("maxSessions", "max"),
    ] {
        if let Some(v) = p.get(from).filter(|v| !v.is_null()) {
            out.insert(to.into(), v.clone());
        }
    }
    Value::Object(out)
}

/// `list_sessions`: one compact line of facts per session, with its page in the farm's UI.
pub fn session_list(base: &str, sessions: &Value) -> Value {
    let rows: Vec<Value> = sessions
        .as_array()
        .map(|ss| ss.iter().map(|s| session_row(base, s)).collect())
        .unwrap_or_default();
    json!({ "count": rows.len(), "sessions": rows })
}

fn session_row(base: &str, s: &Value) -> Value {
    let mut row = Map::new();
    for key in [
        "id",
        "pool",
        "protocol",
        "state",
        "name",
        "client",
        "createdMs",
        "error",
        "artifacts",
        "artifactError",
    ] {
        if let Some(v) = s.get(key).filter(|v| !v.is_null()) {
            row.insert(key.into(), v.clone());
        }
    }
    if let Some(secs) = duration_secs(s) {
        row.insert("durationSecs".into(), json!(secs));
    }
    // Agents link people to the session; without the address they make one up.
    if let Some(id) = s.get("id").and_then(Value::as_str) {
        row.insert("webUi".into(), json!(format!("{base}/sessions/{id}")));
    }
    Value::Object(row)
}

fn duration_secs(s: &Value) -> Option<f64> {
    let start = s.get("startedMs")?.as_u64()?;
    let end = s.get("endedMs")?.as_u64()?;
    Some((end.saturating_sub(start) as f64 / 100.0).round() / 10.0)
}

/// `get_session`: the session plus where to watch it and fetch its artifacts.
pub fn session_detail(base: &str, s: &Value) -> Value {
    let mut out = s.clone();
    let id = s.get("id").and_then(Value::as_str).unwrap_or_default();
    let artifacts: Map<String, Value> = s
        .get("artifacts")
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .map(|n| {
                    (
                        n.to_owned(),
                        json!(format!("{base}/api/sessions/{id}/artifacts/{n}")),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(obj) = out.as_object_mut() {
        obj.insert("webUi".into(), json!(format!("{base}/sessions/{id}")));
        obj.insert("artifactUrls".into(), Value::Object(artifacts));
        if let Some(secs) = duration_secs(s) {
            obj.insert("durationSecs".into(), json!(secs));
        }
        obj.insert(
            "note".into(),
            json!("artifact URLs need the API key (Authorization: Bearer $HEARTH_KEY)"),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_renames_and_drops_nulls() {
        let me = json!({"team": "qa", "activeSessions": 2, "maxSessions": 0});
        let pools = json!([
            {"name": "chromium", "kind": "browser", "engine": "chromium", "protocol": "playwright",
             "playwrightVersion": "1.65", "maxSessions": 50, "ready": 2, "leased": 1, "queued": 0},
            {"name": "pixel", "kind": "device", "platform": "android", "deviceName": "Pixel 8",
             "osVersion": "15", "protocol": "appium", "maxSessions": 10, "ready": 0, "leased": 0,
             "queued": 3, "engine": null}
        ]);
        let s = status(&me, &pools);
        assert_eq!(s["limit"], "none");
        assert_eq!(s["running"], 2);
        assert_eq!(s["pools"][0]["busy"], 1);
        assert_eq!(s["pools"][0]["playwright"], "1.65");
        assert_eq!(s["pools"][1]["device"], "Pixel 8");
        assert_eq!(s["pools"][1]["queued"], 3);
        assert!(s["pools"][1].get("engine").is_none());
    }

    #[test]
    fn status_shows_a_numeric_limit() {
        let s = status(
            &json!({"team": "qa", "activeSessions": 0, "maxSessions": 5}),
            &json!([]),
        );
        assert_eq!(s["limit"], 5);
    }

    #[test]
    fn session_rows_are_compact_with_duration() {
        let list = json!([{"id": "a", "team": "qa", "pool": "p", "protocol": "webdriver",
            "state": "done", "pod": "pod-1", "createdMs": 1, "startedMs": 1000, "endedMs": 13_460,
            "error": null, "artifacts": ["video.mp4"], "artifactPrefix": "qa/x"}]);
        let out = session_list("http://farm", &list);
        assert_eq!(out["count"], 1);
        let row = &out["sessions"][0];
        assert_eq!(row["durationSecs"], 12.5);
        assert_eq!(row["webUi"], "http://farm/sessions/a");
        assert!(row.get("pod").is_none() && row.get("error").is_none());
        assert!(row.get("artifactError").is_none());
    }

    #[test]
    fn lost_files_are_shown() {
        let lost = "video.mp4 was not saved: the farm answered 500";
        let s = json!({"id": "a", "state": "done", "artifacts": [], "artifactError": lost});
        let out = session_list("http://farm", &json!([s]));
        assert_eq!(out["sessions"][0]["artifactError"], lost);
        assert_eq!(session_detail("http://farm", &s)["artifactError"], lost);
    }

    #[test]
    fn detail_links_artifacts_and_the_ui() {
        let s = json!({"id": "abc", "artifacts": ["video.mp4", "device.log"]});
        let d = session_detail("http://farm", &s);
        assert_eq!(d["webUi"], "http://farm/sessions/abc");
        assert_eq!(
            d["artifactUrls"]["device.log"],
            "http://farm/api/sessions/abc/artifacts/device.log"
        );
    }
}
