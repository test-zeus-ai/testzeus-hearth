//! Running the agent as a login service, so it starts at login and comes back after a crash or a
//! reboot: a LaunchAgent on macOS (simulators need the logged-in user's session, so not a
//! LaunchDaemon) and a systemd user unit on Linux.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub const LABEL: &str = "com.testzeus.hearth.agent";

/// Where the settings `hearth-agent join` writes live.
pub fn config_dir() -> Result<PathBuf> {
    if let Some(d) = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(d).join("hearth-agent"));
    }
    Ok(home()?.join(".config").join("hearth-agent"))
}

pub fn default_config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("agent.toml"))
}

fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .context("HOME is not set")
}

/// Where the service definition goes on this OS.
pub fn unit_path() -> Result<PathBuf> {
    if cfg!(target_os = "macos") {
        Ok(home()?
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")))
    } else {
        Ok(home()?.join(".config/systemd/user/hearth-agent.service"))
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The LaunchAgent. `PATH` is copied from the shell that ran `join`, so the service finds
/// `xcrun`, `appium` and the Android tools the same way.
pub fn launchd_plist(exe: &Path, config: &Path, log_dir: &Path, path_env: &str) -> String {
    let e = |p: &Path| xml_escape(&p.display().to_string());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe}</string>
    <string>--config</string>
    <string>{config}</string>
    <string>run</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>{path}</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>10</integer>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>{log}/agent.log</string>
  <key>StandardErrorPath</key><string>{log}/agent.log</string>
</dict>
</plist>
"#,
        exe = e(exe),
        config = e(config),
        log = e(log_dir),
        path = xml_escape(path_env),
    )
}

/// The systemd user unit.
pub fn systemd_unit(exe: &Path, config: &Path, path_env: &str) -> String {
    format!(
        "[Unit]\nDescription=Hearth device agent\nAfter=network-online.target\n\n\
         [Service]\nExecStart=\"{}\" --config \"{}\" run\nEnvironment=\"PATH={}\"\n\
         Restart=always\nRestartSec=10\n\n[Install]\nWantedBy=default.target\n",
        exe.display(),
        config.display(),
        path_env.replace('"', "")
    )
}

fn sh(program: &str, args: &[&str]) -> Result<std::process::Output> {
    std::process::Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("running {program}"))
}

fn uid() -> Result<String> {
    let out = sh("id", &["-u"])?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Writes the service definition and (re)starts it.
pub fn install(config: &Path, log_dir: &Path) -> Result<PathBuf> {
    let exe = std::env::current_exe().context("finding this program")?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let path_env = std::env::var("PATH").unwrap_or_default();
    let unit = unit_path()?;
    if let Some(dir) = unit.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::create_dir_all(log_dir)?;
    if cfg!(target_os = "macos") {
        std::fs::write(&unit, launchd_plist(&exe, config, log_dir, &path_env))?;
        let domain = format!("gui/{}", uid()?);
        // Reloads a running agent; fails harmlessly the first time.
        let _ = sh("launchctl", &["bootout", &format!("{domain}/{LABEL}")]);
        let out = sh(
            "launchctl",
            &["bootstrap", &domain, &unit.display().to_string()],
        )?;
        if !out.status.success() {
            bail!(
                "launchctl bootstrap failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    } else {
        std::fs::write(&unit, systemd_unit(&exe, config, &path_env))?;
        for args in [
            &["--user", "daemon-reload"][..],
            &["--user", "enable", "--now", "hearth-agent.service"][..],
            &["--user", "restart", "hearth-agent.service"][..],
        ] {
            let out = sh("systemctl", args)?;
            if !out.status.success() {
                bail!(
                    "systemctl {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
        }
    }
    Ok(unit)
}

/// Stops the service and removes its definition. Fine to call when it is not installed.
pub fn uninstall() -> Result<bool> {
    let unit = unit_path()?;
    if !unit.exists() {
        return Ok(false);
    }
    if cfg!(target_os = "macos") {
        let _ = sh(
            "launchctl",
            &["bootout", &format!("gui/{}/{LABEL}", uid()?)],
        );
    } else {
        let _ = sh(
            "systemctl",
            &["--user", "disable", "--now", "hearth-agent.service"],
        );
    }
    std::fs::remove_file(&unit).with_context(|| format!("removing {}", unit.display()))?;
    Ok(true)
}

/// The address the farm should use to call this agent. A farm on this same machine (kind,
/// Docker Desktop) reaches the host as `host.docker.internal`; otherwise it is the address of the
/// interface this machine uses to reach the farm.
pub fn advertise_url(farm: &str, port: u16) -> Result<String> {
    let url = reqwest::Url::parse(farm).with_context(|| format!("{farm} is not a URL"))?;
    let host = url.host_str().context("the farm URL has no host")?;
    if matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]") {
        return Ok(format!("http://host.docker.internal:{port}"));
    }
    let farm_port = url.port_or_known_default().unwrap_or(443);
    let target = std::net::ToSocketAddrs::to_socket_addrs(&(host, farm_port))
        .with_context(|| format!("cannot resolve {host}"))?
        .next()
        .with_context(|| format!("{host} has no address"))?;
    let bind = if target.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    // Connecting a UDP socket sends nothing; it only picks the outgoing interface.
    let sock = std::net::UdpSocket::bind(bind)?;
    sock.connect(target)?;
    let ip = sock.local_addr()?.ip();
    Ok(match ip {
        std::net::IpAddr::V6(v6) => format!("http://[{v6}]:{port}"),
        v4 => format!("http://{v4}:{port}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plist_runs_the_agent_with_its_config_and_path() {
        let p = launchd_plist(
            Path::new("/Users/q/.local/bin/hearth-agent"),
            Path::new("/Users/q/.config/hearth-agent/agent.toml"),
            Path::new("/Users/q/Library/Logs/hearth-agent"),
            "/opt/homebrew/bin:/usr/bin",
        );
        assert!(p.contains("<string>/Users/q/.local/bin/hearth-agent</string>"));
        assert!(p.contains("<string>run</string>"));
        assert!(p.contains("/opt/homebrew/bin:/usr/bin"));
        assert!(p.contains("<key>KeepAlive</key><true/>"));
        assert!(p.contains(LABEL));
        let odd = launchd_plist(Path::new("/a&b"), Path::new("/c"), Path::new("/l"), "x<y");
        assert!(odd.contains("/a&amp;b") && odd.contains("x&lt;y"));
    }

    #[test]
    fn the_unit_restarts_the_agent() {
        let u = systemd_unit(
            Path::new("/usr/bin/hearth-agent"),
            Path::new("/c.toml"),
            "/usr/bin",
        );
        assert!(u.contains("ExecStart=\"/usr/bin/hearth-agent\" --config \"/c.toml\" run"));
        assert!(u.contains("Restart=always"));
    }

    #[test]
    fn a_farm_on_this_machine_reaches_us_through_docker() {
        assert_eq!(
            advertise_url("http://localhost:8080", 4800).unwrap(),
            "http://host.docker.internal:4800"
        );
        let remote = advertise_url("http://127.0.0.2:8080", 4801).unwrap();
        assert!(
            remote.ends_with(":4801") && remote.starts_with("http://127."),
            "{remote}"
        );
    }
}
