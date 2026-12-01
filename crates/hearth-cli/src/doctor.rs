//! `hearth doctor`: checks the tools, the cluster, the farm and the key, and says what to fix.

use anyhow::{Result, bail};

use crate::exec::{installed, output};
use crate::profile::{self, FarmArgs};

struct Report {
    failed: usize,
}

impl Report {
    fn check(&mut self, ok: bool, what: &str, fix: &str) {
        if ok {
            println!("  ok    {what}");
        } else {
            self.failed += 1;
            println!("  FAIL  {what}\n        -> {fix}");
        }
    }

    /// Worth a look, but not a failure.
    fn warn(&self, what: &str, fix: &str) {
        println!("  warn  {what}\n        -> {fix}");
    }
}

pub fn run(args: FarmArgs) -> Result<()> {
    let mut r = Report { failed: 0 };
    println!("Tools");
    for tool in ["kubectl", "helm"] {
        r.check(
            installed(tool),
            tool,
            &format!(
                "install {tool}: https://test-zeus-ai.github.io/testzeus-hearth/guide/install/"
            ),
        );
    }
    let saved = profile::load();
    // Docker and kind matter for a local farm (or before the first `hearth up local`).
    if saved.as_ref().is_none_or(|p| p.kind == "local") {
        r.check(
            installed("kind"),
            "kind",
            "install kind: https://kind.sigs.k8s.io/docs/user/quick-start/",
        );
        let docker_up = output("docker", &["info", "--format", "{{.ServerVersion}}"]).is_ok();
        r.check(
            docker_up,
            "Docker running",
            "start Docker Desktop (or the Docker daemon)",
        );
    }
    println!("Farm");
    match &saved {
        Some(p) => {
            println!(
                "        {} farm, context {}, namespace {}",
                p.kind, p.context, p.namespace
            );
            let pods = output(
                "kubectl",
                &[
                    "--context",
                    &p.context,
                    "-n",
                    &p.namespace,
                    "get",
                    "pods",
                    "-o",
                    "jsonpath={range .items[*]}{.metadata.labels.app\\.kubernetes\\.io/component} {.status.phase}{\"\\n\"}{end}",
                ],
            );
            r.check(
                pods.is_ok(),
                "cluster reachable",
                &format!("check `kubectl --context {} get nodes`", p.context),
            );
            let pods = pods.unwrap_or_default();
            for part in ["gateway", "operator", "redis"] {
                let running = pods
                    .lines()
                    .any(|l| l.starts_with(&format!("{part} ")) && l.ends_with("Running"));
                r.check(running, &format!("{part} running"), &format!("kubectl --context {} -n {} describe pods -l app.kubernetes.io/component={part}", p.context, p.namespace));
            }
        }
        None => println!("        no saved farm (run `hearth up`); checking the URL and key only"),
    }
    let farm = args.farm();
    r.check(
        farm.is_ok(),
        "API key available",
        "set HEARTH_KEY or run `hearth up`",
    );
    if let Ok(farm) = farm {
        let me = farm.get("/api/me");
        r.check(
            me.is_ok(),
            &format!("gateway answers at {}", farm.url),
            "is the gateway reachable from here? `hearth status` shows the error",
        );
        let admin = me.as_ref().is_ok_and(|m| m["admin"] == true);
        if let Ok(pools) = farm.get("/api/pools") {
            let list = pools.as_array().cloned().unwrap_or_default();
            r.check(
                !list.is_empty(),
                "pools defined",
                "add pools under `pools:` in the chart values",
            );
            for p in list {
                let name = p["name"].as_str().unwrap_or("?");
                let warm = p["ready"].as_u64().unwrap_or(0) + p["leased"].as_u64().unwrap_or(0) > 0;
                let device = p["kind"] == "device";
                let fix = if device && admin {
                    "add a Mac with `hearth hosts add <name>`, or check `hearth hosts`"
                } else if device {
                    "ask a farm admin to add a Mac (`hearth hosts add`) for this pool"
                } else {
                    "pods still starting? `kubectl get pods`; images pulling on first install"
                };
                r.check(
                    warm,
                    &format!(
                        "pool {name} has {} ready",
                        if device { "devices" } else { "browsers" }
                    ),
                    fix,
                );
            }
        }
        if admin {
            hosts(&mut r, &farm);
        }
    }
    if r.failed > 0 {
        bail!("{} check(s) failed", r.failed);
    }
    println!("\nAll good.");
    Ok(())
}

/// Admins: hosts that are offline or cannot be called back, and device pools people wait on.
fn hosts(r: &mut Report, farm: &crate::remote::Farm) {
    println!("Hosts");
    let hosts = match farm.get("/api/hosts") {
        Ok(h) => h.as_array().cloned().unwrap_or_default(),
        Err(e) => {
            r.warn(
                &format!("cannot list hosts: {e}"),
                "upgrade the chart if this farm predates host management",
            );
            return;
        }
    };
    if hosts.is_empty() {
        println!("        no hosts (add a Mac with `hearth hosts add mac-1`)");
    }
    for h in &hosts {
        let name = h["name"].as_str().unwrap_or("?");
        if h["reachable"] == false {
            r.warn(
                &format!(
                    "host {name} cannot be reached: {}",
                    h["reachError"].as_str().unwrap_or("")
                ),
                "open port 4800 on the Mac, or rejoin with `--advertise http://<address>:4800` \
                 (`hearth hosts join-code`)",
            );
        } else if h["status"] == "offline" {
            r.warn(
                &format!("host {name} is offline"),
                "is the Mac on and its user logged in? Log: ~/Library/Logs/hearth-agent/agent.log",
            );
        } else if h["status"] == "waiting" {
            r.warn(
                &format!("host {name} has not joined yet"),
                &format!(
                    "run the join command on it; `hearth hosts join-code {name}` makes a new one"
                ),
            );
        } else {
            r.check(
                true,
                &format!("host {name} {}", h["status"].as_str().unwrap_or("")),
                "",
            );
        }
    }
    if let Ok(pools) = farm.get("/api/pools") {
        for hint in crate::hosts::view::shortage_hints(&pools) {
            r.warn(&hint, "add a Mac with `hearth hosts add <name>`");
        }
    }
}
