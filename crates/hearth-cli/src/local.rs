//! `hearth up local`: a kind cluster on this machine, the farm on http://localhost:8080.

use anyhow::{Context, Result};

use crate::exec::{Runner, Step, output, require, run_step};
use crate::install::{ChartArgs, chart_steps, print_ready};
use crate::profile::{self, Profile};

const LOCAL_PORT: u16 = 8080;
const NODE_PORT: u16 = 30080;

#[derive(Debug, Clone, clap::Args)]
pub struct LocalArgs {
    /// kind cluster name.
    #[arg(long, default_value = DEFAULT_CLUSTER)]
    pub cluster: String,
    /// Use images built on this machine (`docker build --target ...`) instead of pulling them.
    #[arg(long)]
    pub local_images: bool,
    /// Tag of the local images for --local-images.
    #[arg(long, default_value = "dev")]
    pub tag: String,
    /// Playwright version of the local browser image for --local-images.
    #[arg(long, default_value = "1.65")]
    pub playwright: String,
    #[command(flatten)]
    pub chart: ChartArgs,
}

pub fn up(a: &LocalArgs) -> Result<()> {
    let runner = Runner {
        dry_run: a.chart.dry_run,
    };
    require(&["kind", "helm", "kubectl", "docker"], a.chart.dry_run)?;
    let context = format!("kind-{}", a.cluster);
    let exists = output("kind", &["get", "clusters"])
        .map(|o| o.lines().any(|l| l == a.cluster))
        .unwrap_or(false);
    let mut steps = Vec::new();
    if !exists {
        steps.extend(cluster_steps(&a.cluster));
    }
    runner.execute(&steps)?;
    let mut sets: Vec<String> = [
        "gateway.replicas=1".to_string(),
        "gateway.service.type=NodePort".to_string(),
        format!("gateway.service.nodePort={NODE_PORT}"),
        "gateway.drainSeconds=30".to_string(),
    ]
    .to_vec();
    if a.local_images {
        sets.extend(local_image_sets(a, runner)?);
    }
    runner.execute(&chart_steps(&a.chart, &context, &sets))?;
    let url = format!("http://localhost:{LOCAL_PORT}");
    let p = Profile {
        kind: "local".into(),
        url: url.clone(),
        context,
        namespace: a.chart.namespace.clone(),
        release: a.chart.release.clone(),
        cluster: a.cluster.clone(),
        ..Default::default()
    };
    if a.chart.dry_run {
        return Ok(());
    }
    profile::save(&p)?;
    let key = crate::kube::team_key(&p, "default").ok();
    print_ready(&url, key.as_deref())
}

/// The kind cluster `hearth up local` makes unless told otherwise.
pub const DEFAULT_CLUSTER: &str = "hearth";

pub fn down(cluster: &str, dry_run: bool) -> Result<()> {
    Runner { dry_run }.execute(&[run_step("kind", &["delete", "cluster", "--name", cluster])])
}

fn cluster_steps(name: &str) -> Vec<Step> {
    let config = format!(
        "kind: Cluster\napiVersion: kind.x-k8s.io/v1alpha4\nnodes:\n  - role: control-plane\n    \
         extraPortMappings:\n      - containerPort: {NODE_PORT}\n        hostPort: {LOCAL_PORT}\n        protocol: TCP\n"
    );
    let path = std::env::temp_dir().join(format!("hearth-kind-{name}.yaml"));
    let p = path.to_string_lossy().to_string();
    vec![
        Step::Write(path, config),
        run_step(
            "kind",
            &["create", "cluster", "--name", name, "--config", &p],
        ),
    ]
}

/// Tags each local image by its content and loads it into kind, so a rebuild changes the pod
/// templates and the operator replaces pods running an older build.
fn local_image_sets(a: &LocalArgs, runner: Runner) -> Result<Vec<String>> {
    let gw = load(a, runner, "hearth-gateway", &a.tag)?;
    let op = load(a, runner, "hearth-operator", &a.tag)?;
    let wd = load(a, runner, "hearth-browser-webdriver", &a.tag)?;
    let br = load(a, runner, "hearth-browser", &a.playwright)?;
    if op != gw {
        // Gateway and operator share `image.tag`; give the operator the gateway's content tag.
        runner.run(
            "docker",
            &[
                "tag",
                &format!("hearth-operator:{op}"),
                &format!("hearth-operator:{gw}"),
            ],
        )?;
        runner.run(
            "kind",
            &[
                "load",
                "docker-image",
                &format!("hearth-operator:{gw}"),
                "--name",
                &a.cluster,
            ],
        )?;
    }
    let suffix = br.rsplit('-').next().unwrap_or_default().to_string();
    Ok(vec![
        "image.registry=docker.io/library".into(),
        format!("image.tag={gw}"),
        "image.pullPolicy=IfNotPresent".into(),
        format!("browser.image=docker.io/library/hearth-browser:{{version}}-{suffix}"),
        format!("browser.webdriverImage=docker.io/library/hearth-browser-webdriver:{wd}"),
    ])
}

fn load(a: &LocalArgs, runner: Runner, repo: &str, tag: &str) -> Result<String> {
    let id = output(
        "docker",
        &[
            "image",
            "inspect",
            "--format",
            "{{.Id}}",
            &format!("{repo}:{tag}"),
        ],
    )
    .with_context(|| format!("build {repo}:{tag} first (see docs/guide/development.md)"))?;
    let short: String = id
        .trim()
        .trim_start_matches("sha256:")
        .chars()
        .take(12)
        .collect();
    let new_tag = format!("{tag}-{short}");
    runner.run(
        "docker",
        &[
            "tag",
            &format!("{repo}:{tag}"),
            &format!("{repo}:{new_tag}"),
        ],
    )?;
    runner.run(
        "kind",
        &[
            "load",
            "docker-image",
            &format!("{repo}:{new_tag}"),
            "--name",
            &a.cluster,
        ],
    )?;
    Ok(new_tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_cluster_maps_the_gateway_port() {
        let steps = cluster_steps("t");
        let Step::Write(_, cfg) = &steps[0] else {
            panic!()
        };
        assert!(cfg.contains("containerPort: 30080") && cfg.contains("hostPort: 8080"));
    }
}
