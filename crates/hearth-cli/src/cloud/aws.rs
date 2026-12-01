//! `hearth up aws`: an EKS cluster made with eksctl (managed node groups that autoscale, the EBS
//! driver for the bundled store), the cluster autoscaler, and the farm behind a Network Load
//! Balancer.

use anyhow::Result;

use super::{ExposeArgs, confirm, finish, wait_for_gateway, warn_if_open};
use crate::exec::{Runner, Step, output, require, run_step};
use crate::install::{ChartArgs, chart_steps, load_balancer_sets, uninstall_steps};
use crate::profile::Profile;

#[derive(Debug, Clone, clap::Args)]
pub struct AwsArgs {
    /// EKS cluster name.
    #[arg(long, default_value = "hearth")]
    pub name: String,
    #[arg(long, env = "AWS_REGION", default_value = "us-east-1")]
    pub region: String,
    /// Kubernetes version.
    #[arg(long, default_value = "1.33")]
    pub kubernetes_version: String,
    /// Instance type of the browser nodes.
    #[arg(long, default_value = "m6i.2xlarge")]
    pub node_type: String,
    /// Fewest browser nodes.
    #[arg(long, default_value_t = 1)]
    pub min_nodes: u32,
    /// Most browser nodes; the cluster autoscaler adds nodes up to this as pools grow.
    #[arg(long, default_value_t = 10)]
    pub max_nodes: u32,
    /// Use the current kubectl context instead of creating a cluster.
    #[arg(long)]
    pub existing_cluster: bool,
    #[command(flatten)]
    pub expose: ExposeArgs,
    #[command(flatten)]
    pub chart: ChartArgs,
}

pub fn context_name(name: &str) -> String {
    format!("hearth-aws-{name}")
}

/// The eksctl cluster config.
pub fn cluster_config(a: &AwsArgs) -> String {
    format!(
        r#"apiVersion: eksctl.io/v1alpha5
kind: ClusterConfig
metadata:
  name: {name}
  region: {region}
  version: "{version}"
  tags:
    app.kubernetes.io/part-of: hearth
iam:
  withOIDC: true
addons:
  - name: vpc-cni
  - name: coredns
  - name: kube-proxy
  - name: aws-ebs-csi-driver
    wellKnownPolicies:
      ebsCSIController: true
managedNodeGroups:
  - name: system
    instanceType: m6i.large
    minSize: 1
    maxSize: 2
    desiredCapacity: 1
    labels: {{ hearth.testzeus.com/role: system }}
  - name: browsers
    instanceType: {node_type}
    minSize: {min}
    maxSize: {max}
    desiredCapacity: {min}
    labels: {{ hearth.testzeus.com/role: browsers }}
    propagateASGTags: true
    iam:
      withAddonPolicies:
        autoScaler: true
"#,
        name = a.name,
        region = a.region,
        version = a.kubernetes_version,
        node_type = a.node_type,
        min = a.min_nodes,
        max = a.max_nodes,
    )
}

pub fn plan(a: &AwsArgs, cluster_exists: bool) -> (String, Vec<Step>) {
    let ctx = if a.existing_cluster {
        current_context()
    } else {
        context_name(&a.name)
    };
    let mut steps = Vec::new();
    if !a.existing_cluster {
        if !cluster_exists {
            let path = std::env::temp_dir().join(format!("hearth-eks-{}.yaml", a.name));
            let p = path.to_string_lossy().to_string();
            steps.push(Step::Note(format!(
                "creating EKS cluster {} in {} (about 20 minutes)",
                a.name, a.region
            )));
            steps.push(Step::Write(path, cluster_config(a)));
            steps.push(run_step("eksctl", &["create", "cluster", "-f", &p]));
        }
        steps.push(run_step(
            "aws",
            &[
                "eks",
                "update-kubeconfig",
                "--name",
                &a.name,
                "--region",
                &a.region,
                "--alias",
                &ctx,
            ],
        ));
        steps.push(run_step(
            "helm",
            &[
                "repo",
                "add",
                "autoscaler",
                "https://kubernetes.github.io/autoscaler",
                "--force-update",
            ],
        ));
        steps.push(run_step(
            "helm",
            &[
                "upgrade",
                "--install",
                "cluster-autoscaler",
                "autoscaler/cluster-autoscaler",
                "--namespace",
                "kube-system",
                "--kube-context",
                &ctx,
                "--set",
                &format!("autoDiscovery.clusterName={}", a.name),
                "--set",
                &format!("awsRegion={}", a.region),
                "--wait",
            ],
        ));
    }
    let sets = load_balancer_sets(
        &[
            ("service.beta.kubernetes.io/aws-load-balancer-type", "nlb"),
            (
                "service.beta.kubernetes.io/aws-load-balancer-scheme",
                "internet-facing",
            ),
        ],
        &a.expose.allow_cidrs,
    );
    steps.extend(chart_steps(&a.chart, &ctx, &sets));
    (ctx, steps)
}

fn current_context() -> String {
    output("kubectl", &["config", "current-context"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub fn up(a: &AwsArgs) -> Result<()> {
    let tools: &[&str] = if a.existing_cluster {
        &["helm", "kubectl"]
    } else {
        &["eksctl", "aws", "helm", "kubectl"]
    };
    require(tools, a.chart.dry_run)?;
    let exists = output(
        "eksctl",
        &["get", "cluster", "--name", &a.name, "--region", &a.region],
    )
    .is_ok();
    warn_if_open(&a.expose);
    if !a.existing_cluster && !exists && !a.chart.dry_run {
        confirm(
            &a.expose,
            &format!(
                "This creates an EKS cluster `{}` in {} with up to {} {} nodes. AWS bills for it until you run `hearth down aws`.",
                a.name,
                a.region,
                a.max_nodes + 1,
                a.node_type
            ),
        )?;
    }
    let (ctx, steps) = plan(a, exists);
    Runner {
        dry_run: a.chart.dry_run,
    }
    .execute(&steps)?;
    if a.chart.dry_run {
        return Ok(());
    }
    let url = wait_for_gateway(&ctx, &a.chart)?;
    finish(Profile {
        kind: "aws".into(),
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
        project: String::new(),
    })
}

/// Removes the farm, then the cluster `hearth up aws` created.
pub fn down(p: &Profile, chart: &ChartArgs, expose: &ExposeArgs, keep_cluster: bool) -> Result<()> {
    let mut steps = uninstall_steps(chart, &p.context);
    if !keep_cluster && !p.cluster.is_empty() {
        if !chart.dry_run {
            confirm(
                expose,
                &format!(
                    "This deletes the EKS cluster `{}` in {} and everything in it.",
                    p.cluster, p.region
                ),
            )?;
        }
        steps.push(run_step(
            "eksctl",
            &[
                "delete", "cluster", "--name", &p.cluster, "--region", &p.region, "--wait",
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
        a: AwsArgs,
    }

    fn args(extra: &[&str]) -> AwsArgs {
        let mut v = vec!["t", "--name", "farm", "--region", "eu-west-1", "--dry-run"];
        v.extend_from_slice(extra);
        T::parse_from(v).a
    }

    #[test]
    fn creates_an_autoscaling_cluster_with_the_ebs_driver() {
        let cfg = cluster_config(&args(&["--max-nodes", "7"]));
        assert!(cfg.contains("name: farm") && cfg.contains("region: eu-west-1"));
        assert!(cfg.contains("aws-ebs-csi-driver") && cfg.contains("autoScaler: true"));
        assert!(cfg.contains("maxSize: 7"));
    }

    #[test]
    fn plan_installs_autoscaler_then_the_chart_behind_an_nlb() {
        let (ctx, steps) = plan(&args(&["--allow-cidr", "10.0.0.0/8"]), false);
        assert_eq!(ctx, "hearth-aws-farm");
        let text = format!("{steps:?}");
        assert!(text.contains("eksctl") && text.contains("cluster-autoscaler"));
        assert!(text.contains("aws-load-balancer-type=nlb"));
        assert!(text.contains("loadBalancerSourceRanges[0]=10.0.0.0/8"));
        let (_, again) = plan(&args(&[]), true);
        assert!(!format!("{again:?}").contains("\"create\", \"cluster\""));
    }
}
