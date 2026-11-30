//! `hearth`: run a farm on your laptop in one line, and manage keys.
//!
//! It drives the tools you already have (kind, helm, kubectl, docker) and prints what it runs.

use std::process::{Command, Stdio};

mod remote;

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
        /// Extra values files for the chart.
        #[arg(long = "values", short = 'f')]
        values: Vec<String>,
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
    /// Print the token a device host's agent uses (`agents:` in the chart values).
    AgentToken {
        host: String,
        #[arg(long, short, default_value = "hearth")]
        namespace: String,
    },
    /// Show pools, capacity and queues.
    Status {
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Manage apps for device sessions.
    App {
        #[command(subcommand)]
        command: AppCmd,
    },
}

#[derive(Debug, Subcommand)]
enum AppCmd {
    /// Upload an .apk or a zipped simulator .app; prints its hearth:app:<sha256> reference.
    Upload {
        file: std::path::PathBuf,
        #[command(flatten)]
        farm: FarmArgs,
    },
}

#[derive(Debug, clap::Args)]
struct FarmArgs {
    /// The farm's URL.
    #[arg(long, env = "HEARTH_URL", default_value = "http://localhost:8080")]
    url: String,
    /// An API key; defaults to the "default" team's key from the local cluster.
    #[arg(long, env = "HEARTH_KEY")]
    key: Option<String>,
}

impl FarmArgs {
    fn farm(self) -> Result<remote::Farm> {
        let key = match self.key {
            Some(k) => k,
            None => team_key("default", "hearth")?,
        };
        Ok(remote::Farm { url: self.url, key })
    }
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
            values,
        } => up(
            &cluster,
            &chart,
            local_images,
            &tag,
            &playwright,
            &sets,
            &values,
        ),
        Cmd::Down { cluster } => run("kind", &["delete", "cluster", "--name", &cluster]),
        Cmd::Key { team, namespace } => {
            println!("{}", team_key(&team, &namespace)?);
            Ok(())
        }
        Cmd::AgentToken { host, namespace } => {
            println!(
                "{}",
                secret_value(&format!("hearth-agent-{host}"), "token", &namespace, None)?
            );
            Ok(())
        }
        Cmd::Status { farm } => remote::status(&farm.farm()?),
        Cmd::App {
            command: AppCmd::Upload { file, farm },
        } => remote::upload_app(&farm.farm()?, &file),
    }
}

fn up(
    cluster: &str,
    chart: &str,
    local: bool,
    tag: &str,
    pw: &str,
    sets: &[String],
    values: &[String],
) -> Result<()> {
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
        // Tag each local image by its content, so an upgrade changes the pod templates and the
        // operator replaces pods running an older build.
        let gw = load_local(cluster, "hearth-gateway", tag)?;
        let op = load_local(cluster, "hearth-operator", tag)?;
        let wd = load_local(cluster, "hearth-browser-webdriver", tag)?;
        let br = load_local(cluster, "hearth-browser", pw)?;
        let suffix = |t: &str| t.rsplit('-').next().unwrap_or_default().to_string();
        for s in [
            "image.registry=docker.io/library".to_string(),
            format!("image.tag={gw}"),
            "image.pullPolicy=IfNotPresent".to_string(),
            format!(
                "browser.image=docker.io/library/hearth-browser:{{version}}-{}",
                suffix(&br)
            ),
            format!("browser.webdriverImage=docker.io/library/hearth-browser-webdriver:{wd}"),
        ] {
            args.extend(["--set".to_string(), s]);
        }
        if op != gw {
            // Gateway and operator share image.tag; give the operator the same content tag.
            run(
                "docker",
                &[
                    "tag",
                    &format!("hearth-operator:{op}"),
                    &format!("hearth-operator:{gw}"),
                ],
            )?;
            run(
                "kind",
                &[
                    "load",
                    "docker-image",
                    &format!("hearth-operator:{gw}"),
                    "--name",
                    cluster,
                ],
            )?;
        }
    }
    for f in values {
        args.extend(["--values".to_string(), f.clone()]);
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

/// Tags `repo:tag` as `repo:tag-<content id>`, loads it into kind and returns the new tag.
fn load_local(cluster: &str, repo: &str, tag: &str) -> Result<String> {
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
    .with_context(|| format!("build {repo}:{tag} first (see README: Develop)"))?;
    let short: String = id
        .trim()
        .trim_start_matches("sha256:")
        .chars()
        .take(12)
        .collect();
    let new_tag = format!("{tag}-{short}");
    run(
        "docker",
        &[
            "tag",
            &format!("{repo}:{tag}"),
            &format!("{repo}:{new_tag}"),
        ],
    )?;
    run(
        "kind",
        &[
            "load",
            "docker-image",
            &format!("{repo}:{new_tag}"),
            "--name",
            cluster,
        ],
    )?;
    Ok(new_tag)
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
    secret_value(&format!("hearth-key-{team}"), "key", ns, context)
        .with_context(|| format!("no key for team {team:?}"))
}

fn secret_value(secret: &str, field: &str, ns: &str, context: Option<&str>) -> Result<String> {
    let path = format!("jsonpath={{.data.{field}}}");
    let mut args = vec!["-n", ns, "get", "secret", secret, "-o", &path];
    if let Some(c) = context {
        args.extend(["--context", c]);
    }
    let b64 = output("kubectl", &args).with_context(|| format!("cannot read Secret {secret}"))?;
    decode_base64(b64.trim()).with_context(|| format!("Secret {secret} is not valid base64"))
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
