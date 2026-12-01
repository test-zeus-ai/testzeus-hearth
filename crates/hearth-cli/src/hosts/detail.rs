//! `hearth hosts show` and `hearth hosts devices`: one host in full, and what it can run.

use serde_json::Value;

use super::view::{ago, capacity_use, devices_summary, note};

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn list(v: &Value) -> String {
    let items: Vec<&str> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if items.is_empty() {
        "-".into()
    } else {
        items.join(", ")
    }
}

/// `27.2` for a fact of `Xcode 27.2` or `27.2`.
pub fn xcode(facts: &Value) -> String {
    match facts["xcode"].as_str() {
        Some(x) => x.trim_start_matches("Xcode").trim().to_string(),
        None => "not installed".into(),
    }
}

/// Items joined by `, `, in lines of at most `width` characters.
fn wrap(items: &[String], indent: &str, width: usize) -> String {
    let mut out = String::new();
    let mut line = String::new();
    for (i, item) in items.iter().enumerate() {
        let piece = if i + 1 < items.len() {
            format!("{item}, ")
        } else {
            item.clone()
        };
        if !line.is_empty() && indent.len() + line.len() + piece.len() > width {
            out.push_str(&format!("{indent}{}\n", line.trim_end()));
            line.clear();
        }
        line.push_str(&piece);
    }
    if !line.is_empty() {
        out.push_str(&format!("{indent}{line}\n"));
    }
    out
}

/// The newest plain iPhone (`iPhone 17`), else the first type, for the example line.
fn example_type(types: &[String]) -> Option<&String> {
    types
        .iter()
        .filter_map(|t| Some((t.strip_prefix("iPhone ")?.parse::<u32>().ok()?, t)))
        .max_by_key(|(n, _)| *n)
        .map(|(_, t)| t)
        .or_else(|| types.first())
}

/// `hearth hosts show`.
pub fn detail(now_ms: u64, h: &Value) -> String {
    let mut out = String::new();
    let mut row = |label: &str, value: String| {
        if !value.is_empty() {
            out.push_str(&format!("{label:<12} {value}\n"));
        }
    };
    row("Host", s(h, "name").into());
    row(
        "Status",
        format!("{} (mode {})", s(h, "status"), s(h, "mode")),
    );
    row(
        "Added",
        match s(h, "source") {
            "config" => "from the chart's agents: list (read-only here)".into(),
            _ => h["createdMs"]
                .as_u64()
                .map(|t| ago(now_ms, t))
                .unwrap_or_default(),
        },
    );
    row(
        "Joined",
        h["joinedMs"]
            .as_u64()
            .map(|t| ago(now_ms, t))
            .unwrap_or_default(),
    );
    row(
        "Last seen",
        h["lastSeenMs"]
            .as_u64()
            .map(|t| ago(now_ms, t))
            .unwrap_or_default(),
    );
    row("Agent URL", s(h, "agentUrl").into());
    row(
        "Reachable",
        match h["reachable"].as_bool() {
            Some(true) => "yes".into(),
            Some(false) => format!("NO: {}", s(h, "reachError")),
            None => String::new(),
        },
    );
    let note = note(now_ms, h);
    if !note.starts_with("UNREACHABLE") {
        row("Note", note);
    }
    let f = &h["facts"];
    if f.is_object() {
        row(
            "Machine",
            format!(
                "{} {}, {} cores, {} GB memory, agent {}",
                s(f, "os"),
                s(f, "arch"),
                f["cpus"].as_u64().unwrap_or(0),
                f["memoryMb"].as_u64().unwrap_or(0) / 1024,
                s(f, "agentVersion")
            ),
        );
        row("Xcode", xcode(f));
        row("iOS", list(&f["iosRuntimes"]));
        row("Android AVDs", list(&f["androidAvds"]));
    }
    row(
        "Capacity",
        format!(
            "{} devices planned{}",
            capacity_use(h),
            match h["capacity"].as_u64() {
                Some(_) => " (2 cores and 3 GiB per device, 4 GiB kept for macOS)",
                None => "",
            }
        ),
    );
    row(
        "Plan",
        devices_summary(&serde_json::json!({"plan": h["plan"]})),
    );
    let devices = h["devices"].as_array().cloned().unwrap_or_default();
    if !devices.is_empty() {
        out.push_str(&format!(
            "\n{:<34} {:<22} {:<26} {:<8} SESSION\n",
            "DEVICE", "POOL", "MODEL", "STATE"
        ));
        for d in devices {
            let line = format!(
                "{:<34} {:<22} {:<26} {:<8} {}",
                s(&d, "id"),
                s(&d, "pool"),
                format!("{} {}", s(&d, "deviceName"), s(&d, "osVersion")).trim(),
                s(&d, "state"),
                s(&d, "session")
            );
            out.push_str(line.trim_end());
            out.push('\n');
        }
    }
    out
}

/// `hearth hosts devices`: what the machine can run, as lines to type into `hearth hosts plan`.
pub fn runnable(h: &Value) -> String {
    let name = s(h, "name");
    let f = &h["facts"];
    if !f.is_object() {
        return format!(
            "{name} has not reported what it can run yet (status {}). Run the join command on the \
             Mac first; `hearth hosts join-code {name}` makes a new one.\n",
            s(h, "status")
        );
    }
    let mut out = String::new();
    let strings = |k: &str| -> Vec<String> {
        f[k].as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect()
    };
    let (runtimes, types, avds) = (
        strings("iosRuntimes"),
        strings("iosDeviceTypes"),
        strings("androidAvds"),
    );
    if let Some(cap) = h["capacity"].as_u64() {
        out.push_str(&format!("{name} can run about {cap} devices at once.\n\n"));
    }
    if runtimes.is_empty() {
        out.push_str(
            "iOS: no simulator runtimes (install one in Xcode > Settings > Components).\n",
        );
    } else {
        out.push_str(&format!("iOS runtimes: {}\n", runtimes.join(", ")));
        out.push_str(&format!("iOS device types:\n{}", wrap(&types, "  ", 96)));
    }
    if !avds.is_empty() {
        out.push_str(&format!("Android AVDs: {}\n", avds.join(", ")));
    }
    let mut examples = Vec::new();
    if let (Some(t), Some(r)) = (example_type(&types), runtimes.last()) {
        examples.push(format!("\"{t}@{r}=2\""));
    }
    if let Some(a) = avds.first() {
        examples.push(format!("android:{a}=1"));
    }
    if !examples.is_empty() {
        out.push_str(&format!(
            "\nFor example:\n  hearth hosts plan {name} {}\n",
            examples.join(" ")
        ));
    }
    out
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
    fn detail_shows_facts_plan_and_devices() {
        let out = detail(NOW, &mac());
        for want in [
            "Reachable    yes",
            "12 cores, 32 GB",
            "iOS          iOS 26.4, iOS 27.2",
            "Capacity     4/6 devices planned",
            "mac-1-iphone-17-ios-27-2-1",
            "s-1",
        ] {
            assert!(out.contains(want), "missing {want:?} in\n{out}");
        }
    }

    #[test]
    fn runnable_suggests_lines_to_type() {
        let out = runnable(&mac());
        assert!(out.contains("about 6 devices"));
        assert!(
            out.contains(
                "hearth hosts plan mac-1 \"iPhone 17@iOS 27.2=2\" android:Pixel_8_API_35=1"
            )
        );
        let waiting = runnable(&json!({"name": "mac-2", "status": "waiting"}));
        assert!(waiting.contains("has not reported"));
    }

    #[test]
    fn long_lists_wrap_and_examples_prefer_a_plain_iphone() {
        let types: Vec<String> = ["iPad (A16)", "iPhone 16", "iPhone 17", "iPhone 17 Pro"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(example_type(&types).map(String::as_str), Some("iPhone 17"));
        let out = wrap(&types, "  ", 30);
        assert_eq!(
            out,
            "  iPad (A16), iPhone 16,\n  iPhone 17, iPhone 17 Pro\n"
        );
        assert_eq!(xcode(&json!({"xcode": "Xcode 27.2"})), "27.2");
        assert_eq!(xcode(&json!({})), "not installed");
    }
}
