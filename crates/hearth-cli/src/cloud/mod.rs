//! One-command farms on AWS (EKS) and Google Cloud (GKE Autopilot).

pub mod aws;
pub mod gcp;

use std::time::Duration;

use anyhow::{Result, bail};

use crate::exec::output;
use crate::install::{ChartArgs, print_ready};
use crate::profile::{self, Profile};

/// Who may reach the gateway.
#[derive(Debug, Clone, clap::Args)]
pub struct ExposeArgs {
    /// CIDR ranges allowed to reach the gateway's load balancer (repeat for several). Without it the
    /// gateway is open to the internet, protected only by API keys.
    #[arg(long = "allow-cidr")]
    pub allow_cidrs: Vec<String>,
    /// Do not ask for confirmation.
    #[arg(long, short)]
    pub yes: bool,
}

/// Waits for the gateway's load balancer and returns its URL.
pub fn wait_for_gateway(context: &str, c: &ChartArgs) -> Result<String> {
    let svc = format!("{}-gateway", c.release);
    for _ in 0..90 {
        let host = output(
            "kubectl",
            &["--context", context, "-n", &c.namespace, "get", "svc", &svc, "-o",
              "jsonpath={.status.loadBalancer.ingress[0].hostname}{.status.loadBalancer.ingress[0].ip}"],
        )
        .unwrap_or_default();
        if !host.trim().is_empty() {
            return Ok(format!("http://{}", host.trim()));
        }
        std::thread::sleep(Duration::from_secs(10));
    }
    bail!(
        "the gateway's load balancer has no address after 15 minutes; check `kubectl -n {} get svc {svc}`",
        c.namespace
    )
}

/// Saves the profile and prints how to use the farm.
pub fn finish(p: Profile) -> Result<()> {
    profile::save(&p)?;
    let key = crate::kube::team_key(&p, "default").ok();
    print_ready(&p.url, key.as_deref())?;
    println!(
        "The gateway speaks plain HTTP. For anything beyond a trial, put it behind TLS (an Ingress\n\
         with cert-manager, or your cloud's certificate on the load balancer); see\n\
         https://test-zeus-ai.github.io/testzeus-hearth/guide/configuration/#exposing-the-gateway\n"
    );
    Ok(())
}

pub fn warn_if_open(e: &ExposeArgs) {
    if e.allow_cidrs.is_empty() {
        eprintln!(
            "warning: the gateway will be reachable from the whole internet (API keys still apply).\n\
             Pass --allow-cidr <your-office-or-CI-range> to restrict it."
        );
    }
}

/// Asks before creating or deleting billable cloud resources.
pub fn confirm(e: &ExposeArgs, what: &str) -> Result<()> {
    if e.yes {
        return Ok(());
    }
    eprint!("{what}\nType `yes` to continue: ");
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if answer.trim() != "yes" {
        bail!("stopped; nothing was changed");
    }
    Ok(())
}
