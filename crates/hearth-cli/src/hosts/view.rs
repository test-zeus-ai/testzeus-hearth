//! Turning the farm's host and pool answers into text. Pure: every function takes `now_ms`, so the
//! output is testable.

use serde_json::Value;

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// `42s ago`, `5m ago`, `3h ago`, `2d ago`.
pub fn ago(now_ms: u64, ms: u64) -> String {
    let s = now_ms.saturating_sub(ms) / 1000;
    match s {
        0..60 => format!("{s}s ago"),
        60..3600 => format!("{}m ago", s / 60),
        3600..86_400 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

/// `in 59 minutes`, `in 30 seconds`, `expired`.
pub fn until(now_ms: u64, ms: u64) -> String {
    let secs = ms.saturating_sub(now_ms) / 1000;
    match secs {
        0 => "expired".into(),
        1..120 => format!("in {secs} seconds"),
        _ => format!("in {} minutes", secs / 60),
    }
}

/// The one line to paste on the Mac.
pub fn join_command(farm_url: &str, code: &str) -> String {
    let farm = farm_url.trim_end_matches('/');
    format!("curl -fsSL {farm}/join.sh | sh -s -- {farm} {code}")
}

/// Whether a Mac elsewhere is unlikely to reach this farm URL.
pub fn is_loopback(farm_url: &str) -> bool {
    let rest = farm_url.split("://").nth(1).unwrap_or(farm_url);
    let host = rest.split(['/', ':']).next().unwrap_or("");
    matches!(host, "localhost" | "127.0.0.1")
        || rest.starts_with("[::1]")
        || host.ends_with(".localhost")
}

/// Devices the host should run: the plan's total.
pub fn planned(h: &Value) -> u64 {
    h["plan"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| e["count"].as_u64().unwrap_or(0))
        .sum()
}

/// `3 iphone-17-ios-27-2, 1 pixel-8` from the plan, or from the devices of a host without one.
pub fn devices_summary(h: &Value) -> String {
    let mut parts: Vec<(String, u64)> = Vec::new();
    let mut add = |pool: &str, n: u64| match parts.iter_mut().find(|(p, _)| p == pool) {
        Some((_, c)) => *c += n,
        None => parts.push((pool.to_string(), n)),
    };
    let plan = h["plan"].as_array().cloned().unwrap_or_default();
    if plan.is_empty() {
        for d in h["devices"].as_array().into_iter().flatten() {
            add(s(d, "pool"), 1);
        }
    } else {
        for e in &plan {
            add(s(e, "pool"), e["count"].as_u64().unwrap_or(0));
        }
    }
    if parts.is_empty() {
        return "-".into();
    }
    parts
        .iter()
        .map(|(p, n)| format!("{n} {p}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `4/6`: planned devices of the host's capacity; `4/?` before the host reported its size.
pub fn capacity_use(h: &Value) -> String {
    let used = if h["plan"].as_array().is_some_and(|p| !p.is_empty()) {
        planned(h)
    } else {
        h["devices"].as_array().map_or(0, |d| d.len() as u64)
    };
    match h["capacity"].as_u64() {
        Some(cap) => format!("{used}/{cap}"),
        None => format!("{used}/?"),
    }
}

/// What deserves a look: unreachable, offline, over capacity, waiting for its join command.
pub fn note(now_ms: u64, h: &Value) -> String {
    if h["reachable"] == Value::Bool(false) {
        return format!(
            "UNREACHABLE: {}",
            h["reachError"]
                .as_str()
                .unwrap_or("the farm cannot call its agent")
        );
    }
    let cap = h["capacity"].as_u64();
    match s(h, "status") {
        "waiting" => match h["joinExpiresMs"].as_u64() {
            Some(t) => format!("join code expires {}", until(now_ms, t)),
            None => format!("join code expired: hearth hosts join-code {}", s(h, "name")),
        },
        "offline" => "agent not reporting: is the Mac on and logged in?".into(),
        "drained" => "drained: safe to switch off".into(),
        _ if cap.is_some_and(|c| planned(h) > c) => "plan is larger than the capacity".into(),
        _ if s(h, "source") == "config" => "from the chart's agents: (read-only)".into(),
        _ => String::new(),
    }
}

/// `hearth hosts list`.
pub fn table(now_ms: u64, hosts: &Value) -> String {
    let list = hosts.as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        return "No hosts yet. Add a Mac with `hearth hosts add mac-1`.\n".into();
    }
    let mut out = format!(
        "{:<20} {:<9} {:<34} {:>4} {:>8} {:<10} NOTE\n",
        "HOST", "STATUS", "DEVICES", "BUSY", "CAPACITY", "LAST SEEN"
    );
    for h in &list {
        let line = format!(
            "{:<20} {:<9} {:<34} {:>4} {:>8} {:<10} {}",
            s(h, "name"),
            s(h, "status"),
            devices_summary(h),
            h["busy"].as_u64().unwrap_or(0),
            capacity_use(h),
            h["lastSeenMs"]
                .as_u64()
                .map(|t| ago(now_ms, t))
                .unwrap_or_else(|| "never".into()),
            note(now_ms, h)
        );
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// Device pools where people wait with nothing free: a Mac is missing.
pub fn shortage_hints(pools: &Value) -> Vec<String> {
    pools
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["kind"] == "device" && p["ready"].as_u64().unwrap_or(0) == 0)
        .filter_map(|p| {
            let waited = p["oldestWaitSecs"].as_u64().filter(|w| *w >= 60)?;
            Some(format!(
                "Pool {} has had requests waiting {}m with no free device. Add a Mac with \
                 `hearth hosts add <name>`, or more devices with `hearth hosts plan`.",
                s(p, "name"),
                waited / 60
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_800_000_000_000;

    fn mac() -> Value {
        json!({
            "name": "mac-1", "source": "farm", "status": "online", "mode": "active",
            "plan": [{"pool": "iphone-17-ios-27-2", "count": 3}, {"pool": "pixel-8", "count": 1}],
            "createdMs": NOW - 86_400_000, "joinedMs": NOW - 3_600_000, "lastSeenMs": NOW - 4_000,
            "agentUrl": "http://10.0.0.5:4800", "reachable": true,
            "facts": {"os": "macos", "arch": "aarch64", "cpus": 12, "memoryMb": 32768,
                      "agentVersion": "0.9.0", "xcode": "27.0",
                      "iosRuntimes": ["iOS 26.4", "iOS 27.2"],
                      "iosDeviceTypes": ["iPhone 17", "iPad Air 11-inch (M4)"],
                      "androidAvds": ["Pixel_8_API_35"]},
            "capacity": 6,
            "devices": [
                {"id": "mac-1-iphone-17-ios-27-2-1", "pool": "iphone-17-ios-27-2",
                 "platform": "ios", "deviceName": "iPhone 17", "osVersion": "27.2",
                 "state": "leased", "session": "s-1"},
                {"id": "mac-1-iphone-17-ios-27-2-2", "pool": "iphone-17-ios-27-2",
                 "platform": "ios", "deviceName": "iPhone 17", "osVersion": "27.2",
                 "state": "ready"}
            ],
            "busy": 1
        })
    }

    #[test]
    fn times_read_naturally() {
        assert_eq!(ago(NOW, NOW - 4_000), "4s ago");
        assert_eq!(ago(NOW, NOW - 7_200_000), "2h ago");
        assert_eq!(until(NOW, NOW + 3_540_000), "in 59 minutes");
        assert_eq!(until(NOW, NOW + 30_000), "in 30 seconds");
        assert_eq!(until(NOW, NOW - 1), "expired");
    }

    #[test]
    fn the_join_command_is_one_line() {
        assert_eq!(
            join_command("https://farm.test/", "hj_abc"),
            "curl -fsSL https://farm.test/join.sh | sh -s -- https://farm.test hj_abc"
        );
        assert!(is_loopback("http://localhost:8080"));
        assert!(is_loopback("http://127.0.0.1:8080/"));
        assert!(!is_loopback("https://hearth.example.com"));
    }

    #[test]
    fn summaries_count_the_plan() {
        let h = mac();
        assert_eq!(devices_summary(&h), "3 iphone-17-ios-27-2, 1 pixel-8");
        assert_eq!(capacity_use(&h), "4/6");
        let config = json!({"plan": [], "devices": [{"pool": "a"}, {"pool": "a"}, {"pool": "b"}]});
        assert_eq!(devices_summary(&config), "2 a, 1 b");
        assert_eq!(capacity_use(&config), "3/?");
        assert_eq!(devices_summary(&json!({"plan": []})), "-");
    }

    #[test]
    fn notes_flag_what_needs_a_look() {
        let mut h = mac();
        assert_eq!(note(NOW, &h), "");
        h["reachable"] = json!(false);
        h["reachError"] = json!("the farm cannot reach http://10.0.0.5:4800/healthz: timed out");
        assert!(note(NOW, &h).starts_with("UNREACHABLE: the farm cannot reach"));
        let waiting = json!({"name": "mac-2", "status": "waiting", "joinExpiresMs": NOW + 600_000});
        assert_eq!(note(NOW, &waiting), "join code expires in 10 minutes");
        let expired = json!({"name": "mac-2", "status": "waiting"});
        assert!(note(NOW, &expired).contains("hearth hosts join-code mac-2"));
        let drained = json!({"status": "drained"});
        assert_eq!(note(NOW, &drained), "drained: safe to switch off");
        let big = json!({"status": "online", "capacity": 2, "plan": [{"pool": "p", "count": 3}]});
        assert_eq!(note(NOW, &big), "plan is larger than the capacity");
    }

    #[test]
    fn the_table_has_a_row_per_host() {
        let out = table(
            NOW,
            &json!([mac(), {"name": "mac-2", "status": "waiting", "plan": [],
                                              "devices": [], "busy": 0}]),
        );
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("HOST"));
        assert!(
            lines[1].contains("mac-1") && lines[1].contains("4/6") && lines[1].contains("4s ago")
        );
        assert!(lines[2].contains("never") && lines[2].contains("join code expired"));
        assert!(table(NOW, &json!([])).contains("hearth hosts add"));
    }

    #[test]
    fn shortage_needs_a_minute_of_waiting_and_nothing_ready() {
        let pools = json!([
            {"name": "iphones", "kind": "device", "ready": 0, "oldestWaitSecs": 125},
            {"name": "pixels", "kind": "device", "ready": 1, "oldestWaitSecs": 300},
            {"name": "ipads", "kind": "device", "ready": 0, "oldestWaitSecs": 20},
            {"name": "chromium", "kind": "browser", "ready": 0, "oldestWaitSecs": 300}
        ]);
        let hints = shortage_hints(&pools);
        assert_eq!(hints.len(), 1);
        assert!(hints[0].contains("iphones") && hints[0].contains("2m"));
    }
}
