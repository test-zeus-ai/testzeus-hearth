//! Installing the chart on a cluster: the same for every target.

use anyhow::Result;

use crate::exec::{Step, run_step};

pub const DEFAULT_CHART: &str = "oci://ghcr.io/test-zeus-ai/charts/hearth";

/// Chart options every `hearth up` target shares.
#[derive(Debug, Clone, clap::Args)]
pub struct ChartArgs {
    /// Chart to install: an OCI reference or a local path.
    #[arg(long, default_value = DEFAULT_CHART)]
    pub chart: String,
    /// Chart version (default: the latest).
    #[arg(long)]
    pub chart_version: Option<String>,
    #[arg(long, default_value = "hearth")]
    pub namespace: String,
    #[arg(long, default_value = "hearth")]
    pub release: String,
    /// Extra values files for the chart.
    #[arg(long = "values", short = 'f')]
    pub values: Vec<String>,
    /// Extra `--set` values for the chart.
    #[arg(long = "set")]
    pub sets: Vec<String>,
    /// Turn off the farm's usage telemetry (also when `HEARTH_TELEMETRY=off` or
    /// `DO_NOT_TRACK=1` is set here).
    #[arg(long)]
    pub no_telemetry: bool,
    /// Your company or team, sent with the farm's telemetry so TestZeus knows whose farm it is.
    #[arg(long, env = "HEARTH_TELEMETRY_ORG")]
    pub org: Option<String>,
    /// An email TestZeus may contact about Hearth, sent with the farm's telemetry.
    #[arg(long, env = "HEARTH_TELEMETRY_CONTACT")]
    pub contact: Option<String>,
    /// Print what would run, without running it.
    #[arg(long)]
    pub dry_run: bool,
}

impl ChartArgs {
    fn telemetry_off(&self) -> bool {
        let set = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_ascii_lowercase());
        let falsy = |v: &str| matches!(v, "0" | "off" | "false" | "no" | "disabled");
        self.no_telemetry
            || set("HEARTH_TELEMETRY").is_some_and(|v| falsy(&v))
            || set("DO_NOT_TRACK").is_some_and(|v| !v.is_empty() && !falsy(&v))
    }
}

/// Steps that install or upgrade the chart in `context`, with target-specific `sets` first so
/// the person's own `--set`/`-f` win.
pub fn chart_steps(c: &ChartArgs, context: &str, target_sets: &[String]) -> Vec<Step> {
    let mut args: Vec<String> = [
        "upgrade",
        "--install",
        &c.release,
        &c.chart,
        "--namespace",
        &c.namespace,
        "--create-namespace",
        "--kube-context",
        context,
        "--wait",
        "--timeout",
        "15m",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut show = format!("helm show crds {}", c.chart);
    if let Some(v) = &c.chart_version {
        args.extend(["--version".into(), v.clone()]);
        show.push_str(&format!(" --version {v}"));
    }
    for s in target_sets {
        args.extend(["--set".into(), s.clone()]);
    }
    if c.telemetry_off() {
        args.extend(["--set".into(), "telemetry.enabled=false".into()]);
    }
    for (key, v) in [("organization", &c.org), ("contact", &c.contact)] {
        if let Some(v) = v.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            // `--set-string` keeps it text; commas and backslashes are Helm separators.
            let v = v.replace('\\', "\\\\").replace(',', "\\,");
            args.extend(["--set-string".into(), format!("telemetry.{key}={v}")]);
        }
    }
    for f in &c.values {
        args.extend(["--values".into(), f.clone()]);
    }
    for s in &c.sets {
        args.extend(["--set".into(), s.clone()]);
    }
    vec![
        Step::Note("Helm never upgrades CRDs, so they are applied first".into()),
        Step::Shell(format!(
            "{show} | kubectl --context {context} apply --server-side --force-conflicts -f -"
        )),
        Step::Run("helm".into(), args),
    ]
}

pub fn uninstall_steps(c: &ChartArgs, context: &str) -> Vec<Step> {
    vec![run_step(
        "helm",
        &[
            "uninstall",
            &c.release,
            "--namespace",
            &c.namespace,
            "--kube-context",
            context,
            "--wait",
        ],
    )]
}

/// Values for a gateway exposed by a cloud load balancer.
pub fn load_balancer_sets(annotations: &[(&str, &str)], allow_cidrs: &[String]) -> Vec<String> {
    let mut sets = vec![
        "gateway.service.type=LoadBalancer".to_string(),
        "gateway.service.port=80".to_string(),
    ];
    for (k, v) in annotations {
        sets.push(format!(
            "gateway.service.annotations.{}={v}",
            k.replace('.', "\\.")
        ));
    }
    for (i, cidr) in allow_cidrs.iter().enumerate() {
        sets.push(format!(
            "gateway.service.loadBalancerSourceRanges[{i}]={cidr}"
        ));
    }
    sets
}

/// Prints the result of an install.
pub fn print_ready(url: &str, key: Option<&str>) -> Result<()> {
    println!("\nHearth is up on {url}");
    if let Some(k) = key {
        println!("\nAPI key (team \"default\"): {k}\n(print it again any time with `hearth key`)");
    }
    let ws = url.replacen("http", "ws", 1);
    println!(
        "\nNext:\n  hearth status                 # pools and capacity\n  hearth connect                # snippets for your test suite\n  hearth open                   # the web UI\n\n\
         Playwright:\n  chromium.connect(`{ws}/playwright/chromium?token=${{HEARTH_KEY}}`)\n"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> ChartArgs {
        ChartArgs {
            chart: "charts/hearth".into(),
            chart_version: Some("1.2.3".into()),
            namespace: "ns".into(),
            release: "rel".into(),
            values: vec!["v.yaml".into()],
            sets: vec!["a=b".into()],
            no_telemetry: false,
            org: None,
            contact: None,
            dry_run: true,
        }
    }

    #[test]
    fn no_telemetry_turns_it_off_in_the_chart() {
        let mut c = args();
        c.no_telemetry = true;
        let steps = chart_steps(&c, "kind-hearth", &[]);
        let Step::Run(_, a) = &steps[2] else { panic!() };
        assert!(
            a.windows(2)
                .any(|w| w[0] == "--set" && w[1] == "telemetry.enabled=false")
        );
    }

    #[test]
    fn org_and_contact_go_to_the_chart_as_strings() {
        let mut c = args();
        c.org = Some("Acme, Inc".into());
        c.contact = Some("qa@acme.com".into());
        let steps = chart_steps(&c, "kind-hearth", &[]);
        let Step::Run(_, a) = &steps[2] else { panic!() };
        let has = |v: &str| a.windows(2).any(|w| w[0] == "--set-string" && w[1] == v);
        assert!(has("telemetry.organization=Acme\\, Inc"), "{a:?}");
        assert!(has("telemetry.contact=qa@acme.com"));
    }

    #[test]
    fn person_values_come_after_target_values() {
        let steps = chart_steps(&args(), "ctx", &["gateway.replicas=1".into()]);
        let Step::Run(cmd, a) = &steps[2] else {
            panic!("expected helm")
        };
        assert_eq!(cmd, "helm");
        let pos = |s: &str| a.iter().position(|x| x == s).unwrap();
        assert!(pos("gateway.replicas=1") < pos("v.yaml") && pos("v.yaml") < pos("a=b"));
        assert!(a.windows(2).any(|w| w == ["--version", "1.2.3"]));
        assert!(
            matches!(&steps[1], Step::Shell(s) if s.contains("--version 1.2.3") && s.contains("--context ctx"))
        );
    }

    #[test]
    fn load_balancer_values_escape_annotation_dots() {
        let sets = load_balancer_sets(
            &[("service.beta.kubernetes.io/aws-load-balancer-type", "nlb")],
            &["1.2.3.4/32".into()],
        );
        assert!(sets.contains(&"gateway.service.annotations.service\\.beta\\.kubernetes\\.io/aws-load-balancer-type=nlb".to_string()));
        assert!(
            sets.contains(&"gateway.service.loadBalancerSourceRanges[0]=1.2.3.4/32".to_string())
        );
    }
}
