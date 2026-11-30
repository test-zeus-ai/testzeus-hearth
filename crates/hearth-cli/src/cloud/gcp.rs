//! `hearth up gcp`: a GKE Autopilot cluster (Google adds and removes nodes as browser pods come
//! and go) and the farm behind a load balancer.
//!
//! Autopilot does not allow privileged pods, so in-cluster Android emulators need a Standard
//! cluster; browsers, Selenium and agents on hosts work as they are.

use anyhow::{Result, bail};

use super::{ExposeArgs, confirm, finish, wait_for_gateway, warn_if_open};
use crate::exec::{Runner, Step, output, require, run_step};
use crate::install::{ChartArgs, chart_steps, load_balancer_sets, uninstall_steps};
use crate::profile::Profile;

#[derive(Debug, Clone, clap::Args)]
pub struct GcpArgs {
    /// GKE cluster name.
    #[arg(long, default_value = "hearth")]
    pub name: String,
    /// Google Cloud project (default: gcloud's configured project).
    #[arg(long, env = "CLOUDSDK_CORE_PROJECT")]
    pub project: Option<String>,
    #[arg(long, default_value = "us-central1")]
    pub region: String,
    /// Use the current kubectl context instead of creating a cluster.
    #[arg(long)]
    pub existing_cluster: bool,
    #[command(flatten)]
    pub expose: ExposeArgs,
    #[command(flatten)]
    pub chart: ChartArgs,
}

pub fn context_name(project: &str, region: &str, name: &str) -> String {
    format!("gke_{project}_{region}_{name}")
}

pub fn plan(a: &GcpArgs, project: &str, cluster_exists: bool) -> (String, Vec<Step>) {
    let ctx = if a.existing_cluster {
        output("kubectl", &["config", "current-context"])
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    } else {
        context_name(project, &a.region, &a.name)
    };
    let mut steps = Vec::new();
    if !a.existing_cluster {
        if !cluster_exists {
            steps.push(Step::Note(format!(
                "creating GKE Autopilot cluster {} in {} (about 10 minutes)",
                a.name, a.region
            )));
            steps.push(run_step(
                "gcloud",
                &[
                    "container",
                    "clusters",
                    "create-auto",
                    &a.name,
                    "--region",
                    &a.region,
                    "--project",
                    project,
                    "--release-channel",
                    "regular",
                ],
            ));
        }
        steps.push(run_step(
            "gcloud",
            &[
                "container",
                "clusters",
                "get-credentials",
                &a.name,
                "--region",
                &a.region,
                "--project",
                project,
            ],
        ));
    }
    let sets = load_balancer_sets(&[], &a.expose.allow_cidrs);
    steps.extend(chart_steps(&a.chart, &ctx, &sets));
    (ctx, steps)
}

fn project_of(a: &GcpArgs) -> Result<String> {
    if let Some(p) = &a.project {
        return Ok(p.clone());
    }
    let p = output("gcloud", &["config", "get-value", "project"]).unwrap_or_default();
    let p = p.trim();
    if p.is_empty() || p == "(unset)" {
        bail!("no Google Cloud project: pass --project or run `gcloud config set project <id>`");
    }
    Ok(p.to_string())
}

pub fn up(a: &GcpArgs) -> Result<()> {
    let tools: &[&str] = if a.existing_cluster {
        &["helm", "kubectl"]
    } else {
        &["gcloud", "helm", "kubectl"]
    };
    require(tools, a.chart.dry_run)?;
    let project = if a.existing_cluster {
        String::new()
    } else {
        project_of(a)?
    };
    let exists = !a.existing_cluster
        && output(
            "gcloud",
            &[
                "container",
                "clusters",
                "describe",
                &a.name,
                "--region",
                &a.region,
                "--project",
                &project,
                "--format",
                "value(name)",
            ],
        )
        .is_ok();
    warn_if_open(&a.expose);
    if !a.existing_cluster && !exists && !a.chart.dry_run {
        confirm(
            &a.expose,
            &format!(
                "This creates a GKE Autopilot cluster `{}` in {} (project {project}). Google bills for its pods until you run `hearth down gcp`.",
                a.name, a.region
            ),
        )?;
    }
    let (ctx, steps) = plan(a, &project, exists);
    Runner {
        dry_run: a.chart.dry_run,
    }
    .execute(&steps)?;
    if a.chart.dry_run {
        return Ok(());
    }
    let url = wait_for_gateway(&ctx, &a.chart)?;
    finish(Profile {
        kind: "gcp".into(),
        url,
        context: ctx,
        namespace: a.chart.namespace.clone(),
        release: a.chart.release.clone(),
        cluster: if a.existing_cluster {
            String::new()
        } else {
            a.name.clone()
        },
        region: a.region.clone(),
        project,
    })
}

pub fn down(p: &Profile, chart: &ChartArgs, expose: &ExposeArgs, keep_cluster: bool) -> Result<()> {
    let mut steps = uninstall_steps(chart, &p.context);
    if !keep_cluster && !p.cluster.is_empty() {
        if !chart.dry_run {
            confirm(
                expose,
                &format!(
                    "This deletes the GKE cluster `{}` in {} (project {}).",
                    p.cluster, p.region, p.project
                ),
            )?;
        }
        steps.push(run_step(
            "gcloud",
            &[
                "container",
                "clusters",
                "delete",
                &p.cluster,
                "--region",
                &p.region,
                "--project",
                &p.project,
                "--quiet",
            ],
        ));
    }
    Runner {
        dry_run: chart.dry_run,
    }
    .execute(&steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct T {
        #[command(flatten)]
        a: GcpArgs,
    }

    #[test]
    fn plan_creates_autopilot_and_installs_behind_a_load_balancer() {
        let a = T::parse_from([
            "t",
            "--name",
            "farm",
            "--project",
            "p1",
            "--region",
            "europe-west1",
            "--dry-run",
        ])
        .a;
        let (ctx, steps) = plan(&a, "p1", false);
        assert_eq!(ctx, "gke_p1_europe-west1_farm");
        let text = format!("{steps:?}");
        assert!(text.contains("create-auto") && text.contains("get-credentials"));
        assert!(text.contains("gateway.service.type=LoadBalancer"));
        let (_, existing) = plan(&a, "p1", true);
        assert!(!format!("{existing:?}").contains("create-auto"));
    }
}
