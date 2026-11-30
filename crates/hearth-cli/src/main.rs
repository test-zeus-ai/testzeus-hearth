//! `hearth`: run a farm on your laptop in one line, and manage keys.
//!
//! It drives the tools you already have (kind, helm, kubectl, docker) and prints what it runs.

use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

const LOCAL_PORT: u16 = 8080;
const NODE_PORT: u16 = 30080;
const DEFAULT_CHART: &str = "oci://ghcr.io/hearth-dev/charts/hearth";

#[derive(Debug, Parser)]
#[command(name = "hearth", version, about = "A browser farm for Kubernetes")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Create a local kind cluster with a farm on http://localhost:8080.
    Up {
        /// kind cluster name.
        #[arg(long, default_value = "hearth")]
        cluster: String,
        /// Chart to install: a path or an OCI reference.
        #[arg(long, default_value = DEFAULT_CHART)]
        chart: String,
        /// Use images built locally (`docker build --target ...`) instead of pulling them.
        #[arg(long)]
        local_images: bool,
        /// Local image tag for --local-images.
        #[arg(long, default_value = "dev")]
        tag: String,
        /// Playwright version of the browser image for --local-images.
        #[arg(long, default_value = "1.64")]
        playwright: String,
        /// Extra `--set` values for the chart.
        #[arg(long = "set")]
        sets: Vec<String>,
    },
    /// Delete the local cluster.
    Down {
        #[arg(long, default_value = "hearth")]
        cluster: String,
    },
    /// Print a team's API key.
    Key {
        #[arg(default_value = "default")]
        team: String,
        #[arg(long, short, default_value = "hearth")]
        namespace: String,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Cmd::Up {
            cluster,
            chart,
            local_images,
            tag,
            playwright,
            sets,
        } => up(&cluster, &chart, local_images, &tag, &playwright, &sets),
        Cmd::Down { cluster } => run("kind", &["delete", "cluster", "--name", &cluster]),
        Cmd::Key { team, namespace } => {
            println!("{}", team_key(&team, &namespace)?);
            Ok(())
        }
    }
}

fn up(cluster: &str, chart: &str, local: bool, tag: &str, pw: &str, sets: &[String]) -> Result<()> {
    for tool in ["kind", "helm", "kubectl"] {
        if which(tool).is_none() {
            bail!("`{tool}` is not installed; see https://hearth.dev/docs/install");
        }
    }
    if !output("kind", &["get", "clusters"])?
        .lines()
        .any(|l| l == cluster)
    {
        create_cluster(cluster)?;
    }
    let context = format!("kind-{cluster}");
    let mut args: Vec<String> = [
        "upgrade",
        "--install",
        "hearth",
        chart,
        "--namespace",
        "hearth",
        "--create-namespace",
        "--kube-context",
        &context,
        "--wait",
        "--timeout",
        "10m",
        "--set",
        "gateway.replicas=1",
        "--set",
        "gateway.service.type=NodePort",
        "--set",
        &format!("gateway.service.nodePort={NODE_PORT}"),
        "--set",
        "gateway.drainSeconds=30",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if local {
        let browser = format!("hearth-browser:{pw}");
        for image in [
            format!("hearth-gateway:{tag}"),
            format!("hearth-operator:{tag}"),
            format!("hearth-browser-webdriver:{tag}"),
            browser,
        ] {
            run("kind", &["load", "docker-image", &image, "--name", cluster])?;
        }
        for s in [
            "image.registry=docker.io/library".to_string(),
            format!("image.tag={tag}"),
            "image.pullPolicy=IfNotPresent".to_string(),
            "browser.image=docker.io/library/hearth-browser:{version}".to_string(),
            format!("browser.webdriverImage=docker.io/library/hearth-browser-webdriver:{tag}"),
        ] {
            args.extend(["--set".to_string(), s]);
        }
    }
    for s in sets {
        args.extend(["--set".to_string(), s.clone()]);
    }
    // Helm never upgrades CRDs; apply them first so new fields reach the cluster.
    let crds = format!(
        "helm show crds {chart} | kubectl --context {context} apply --server-side --force-conflicts -f -"
    );
    run("sh", &["-c", &crds])?;
    run("helm", &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let key = team_key_ctx("default", "hearth", Some(&context))?;
    println!(
        "\nHearth is up on http://localhost:{LOCAL_PORT}\n\nAPI key (team \"default\"): {key}\n\n\
         Playwright:\n  const browser = await chromium.connect(\"ws://localhost:{LOCAL_PORT}/playwright/chromium?token={key}\");\n"
    );
    Ok(())
}

fn create_cluster(name: &str) -> Result<()> {
    let config = format!(
        "kind: Cluster\napiVersion: kind.x-k8s.io/v1alpha4\nnodes:\n  - role: control-plane\n    \
         extraPortMappings:\n      - containerPort: {NODE_PORT}\n        hostPort: {LOCAL_PORT}\n        protocol: TCP\n"
    );
    let path = std::env::temp_dir().join(format!("hearth-kind-{name}.yaml"));
    std::fs::write(&path, config)?;
    run(
        "kind",
        &[
            "create",
            "cluster",
            "--name",
            name,
            "--config",
            path.to_str().unwrap_or_default(),
        ],
    )
}

fn team_key(team: &str, ns: &str) -> Result<String> {
    team_key_ctx(team, ns, None)
}

fn team_key_ctx(team: &str, ns: &str, context: Option<&str>) -> Result<String> {
    let secret = format!("hearth-key-{team}");
    let mut args = vec![
        "-n",
        ns,
        "get",
        "secret",
        &secret,
        "-o",
        "jsonpath={.data.key}",
    ];
    if let Some(c) = context {
        args.extend(["--context", c]);
    }
    let b64 = output("kubectl", &args).with_context(|| format!("no key for team {team:?}"))?;
    decode_base64(b64.trim()).context("the key Secret is not valid base64")
}

fn decode_base64(s: &str) -> Option<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = Vec::new();
    for c in s.bytes().filter(|&c| c != b'=') {
        bits = (bits << 6) | ALPHABET.iter().position(|&a| a == c)? as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    String::from_utf8(out).ok()
}

fn which(tool: &str) -> Option<()> {
    Command::new(tool)
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()
        .map(|_| ())
}

fn run(cmd: &str, args: &[&str]) -> Result<()> {
    eprintln!("$ {cmd} {}", args.join(" "));
    let status = Command::new(cmd)
        .args(args)
        .status()
        .with_context(|| format!("cannot run {cmd}"))?;
    if !status.success() {
        bail!("{cmd} failed ({status})");
    }
    Ok(())
}

fn output(cmd: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .with_context(|| format!("cannot run {cmd}"))?;
    if !out.status.success() {
        bail!(
            "{cmd} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::decode_base64;

    #[test]
    fn decodes_kubectl_base64() {
        assert_eq!(decode_base64("aHRoX2FiYw==").as_deref(), Some("hth_abc"));
        assert_eq!(decode_base64("!!"), None);
    }
}
