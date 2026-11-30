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
}

pub fn run(args: FarmArgs) -> Result<()> {
    let mut r = Report { failed: 0 };
    println!("Tools");
    for tool in ["kubectl", "helm"] {
        r.check(
            installed(tool),
            tool,
            &format!("install {tool}: https://hearth.dev/guide/install/"),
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
                let fix = if device {
                    "start a hearth-agent for this pool (hearth agent-token <host>)"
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
    }
    if r.failed > 0 {
        bail!("{} check(s) failed", r.failed);
    }
    println!("\nAll good.");
    Ok(())
}
