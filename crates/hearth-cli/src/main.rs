//! `hearth`: set up a farm in one command (on this machine, AWS or Google Cloud), and use it.
//!
//! It drives the tools you already have (kind, helm, kubectl, eksctl, gcloud) and prints every
//! command it runs; `--dry-run` prints the plan without running it.

mod cloud;
mod connect;
mod doctor;
mod exec;
mod hosts;
mod install;
mod kube;
mod local;
mod profile;
mod remote;
mod skills;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

use crate::cloud::ExposeArgs;
use crate::install::ChartArgs;
use crate::profile::FarmArgs;

#[derive(Debug, Parser)]
#[command(
    name = "hearth",
    version,
    about = "A browser and device farm for Kubernetes",
    propagate_version = true
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Set up a farm: `local` (kind on this machine), `aws` (EKS) or `gcp` (GKE Autopilot).
    #[command(subcommand)]
    Up(Target),
    /// Remove the farm `hearth up` made (and its cluster, unless --keep-cluster).
    Down(DownArgs),
    /// Pools, capacity and queues.
    Status(FarmArgs),
    /// Recent sessions of your team.
    Sessions {
        /// Only sessions in this state: queued, running, finishing, done, failed.
        #[arg(long)]
        state: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: u32,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// One session: state, error, artifacts, UI link.
    Session {
        id: String,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Stop a running session.
    Stop {
        id: String,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Download a session's artifacts (video, logs).
    Artifacts {
        id: String,
        /// Where to save them.
        #[arg(long, short, default_value = ".")]
        out: PathBuf,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Print a snippet that points a test suite at the farm.
    Connect {
        #[arg(long, value_enum, default_value = "playwright")]
        framework: connect::Framework,
        #[arg(long, value_enum, default_value = "js")]
        lang: connect::Lang,
        /// Browser engine for Playwright: chromium, firefox or webkit.
        #[arg(long, default_value = "chromium")]
        engine: String,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Open the web UI in your browser (or one session in it).
    Open {
        /// A session to open.
        id: Option<String>,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Check tools, cluster, farm and key, and say what to fix.
    Doctor(FarmArgs),
    /// Print a team's API key.
    Key {
        #[arg(default_value = "default")]
        team: String,
    },
    /// Manage teams and their keys.
    #[command(subcommand)]
    Keys(KeysCmd),
    /// Macs and other device hosts: add one, choose its simulators, drain, remove (admin key).
    Hosts {
        #[command(subcommand)]
        cmd: Option<hosts::HostsCmd>,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Print the token of a host listed under `agents:` in the values (the older way; see `hosts`).
    AgentToken { host: String },
    /// Apps for device sessions.
    #[command(subcommand)]
    App(AppCmd),
    /// Run the MCP server on stdio, for coding agents (Claude Code, Codex, Cursor, Copilot, Gemini CLI).
    Mcp(FarmArgs),
    /// Skills that teach coding agents to set up and use Hearth.
    #[command(subcommand)]
    Skills(SkillsCmd),
}

#[derive(Debug, Subcommand)]
enum SkillsCmd {
    /// Install the skills into ~/.claude/skills (or ./.claude/skills with --project).
    Install {
        /// Install into this project (./.claude/skills) instead of your home folder.
        #[arg(long)]
        project: bool,
    },
}

#[derive(Debug, Subcommand)]
enum Target {
    /// A kind cluster on this machine; the farm on http://localhost:8080.
    Local(local::LocalArgs),
    /// An EKS cluster made with eksctl, autoscaling, behind a Network Load Balancer.
    Aws(cloud::aws::AwsArgs),
    /// A GKE Autopilot cluster, behind a load balancer.
    Gcp(cloud::gcp::GcpArgs),
}

#[derive(Debug, clap::Args)]
struct DownArgs {
    /// Keep the cluster; only remove the farm.
    #[arg(long)]
    keep_cluster: bool,
    #[command(flatten)]
    expose: ExposeArgs,
    #[command(flatten)]
    chart: ChartArgs,
}

#[derive(Debug, Subcommand)]
enum KeysCmd {
    /// Create a team (or change its limit) and print a new key for it.
    Create {
        team: String,
        /// Most sessions the team runs at once; 0 means no limit.
        #[arg(long, default_value_t = 0)]
        max_sessions: u32,
        /// Make it an admin team: its keys can add and manage hosts. Without it, an existing
        /// team keeps what it has.
        #[arg(long)]
        admin: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// List teams, their limits and which are admins.
    List,
}

#[derive(Debug, Subcommand)]
enum AppCmd {
    /// Upload an .apk or a zipped simulator .app; prints its hearth:app:<sha256> reference.
    Upload {
        file: PathBuf,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// List your team's apps.
    List(FarmArgs),
}

fn saved() -> Result<profile::Profile> {
    profile::load()
        .context("no farm set up from this machine; run `hearth up local` (or aws, gcp) first")
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Cmd::Up(Target::Local(a)) => local::up(&a),
        Cmd::Up(Target::Aws(a)) => cloud::aws::up(&a),
        Cmd::Up(Target::Gcp(a)) => cloud::gcp::up(&a),
        Cmd::Down(d) => down(d),
        Cmd::Status(f) => remote::status(&f.farm()?),
        Cmd::Sessions {
            state,
            limit,
            json,
            farm,
        } => remote::sessions(&farm.farm()?, state.as_deref(), limit, json),
        Cmd::Session { id, json, farm } => remote::session(&farm.farm()?, &id, json),
        Cmd::Stop { id, farm } => remote::stop(&farm.farm()?, &id),
        Cmd::Artifacts { id, out, farm } => remote::artifacts(&farm.farm()?, &id, &out),
        Cmd::Connect {
            framework,
            lang,
            engine,
            farm,
        } => connect(framework, lang, &engine, farm),
        Cmd::Open { id, farm } => open(id, farm),
        Cmd::Doctor(f) => doctor::run(f),
        Cmd::Key { team } => {
            println!("{}", kube::team_key(&saved()?, &team)?);
            Ok(())
        }
        Cmd::Keys(KeysCmd::Create {
            team,
            max_sessions,
            admin,
            dry_run,
        }) => {
            let p = saved()?;
            let admin = admin || kube::team_is_admin(&p, &team);
            let key =
                kube::create_team_key(&p, &team, max_sessions, admin, exec::Runner { dry_run })?;
            if !dry_run {
                println!(
                    "Team {team}{} is ready (the farm picks up new keys within a few seconds).\nKey: {key}",
                    if admin { " (admin)" } else { "" }
                );
            }
            Ok(())
        }
        Cmd::Keys(KeysCmd::List) => {
            print!("{}", kube::list_teams(&saved()?)?);
            Ok(())
        }
        Cmd::Hosts { cmd, farm } => hosts::run(cmd, farm),
        Cmd::AgentToken { host } => {
            println!("{}", kube::agent_token(&saved()?, &host)?);
            Ok(())
        }
        Cmd::App(AppCmd::Upload { file, farm }) => remote::upload_app(&farm.farm()?, &file),
        Cmd::App(AppCmd::List(f)) => remote::apps(&f.farm()?),
        Cmd::Mcp(f) => mcp(f),
        Cmd::Skills(SkillsCmd::Install { project }) => {
            let dir = skills::target_dir(project);
            for path in skills::install(&dir)? {
                println!("{}", path.display());
            }
            println!("Installed. Restart your coding agent so it loads them.");
            Ok(())
        }
    }
}

fn down(d: DownArgs) -> Result<()> {
    let p = match profile::load() {
        Some(p) => p,
        // No saved farm (made before profiles, or the file is gone): a kind cluster with the
        // default name is the local farm.
        None if exec::output("kind", &["get", "clusters"])
            .is_ok_and(|out| out.lines().any(|l| l.trim() == local::DEFAULT_CLUSTER)) =>
        {
            println!(
                "No saved farm; removing the local kind cluster {:?}.",
                local::DEFAULT_CLUSTER
            );
            profile::Profile {
                kind: "local".into(),
                cluster: local::DEFAULT_CLUSTER.into(),
                namespace: d.chart.namespace.clone(),
                release: d.chart.release.clone(),
                ..Default::default()
            }
        }
        None => saved()?,
    };
    let mut chart = d.chart;
    chart.namespace = p.namespace.clone();
    chart.release = p.release.clone();
    match p.kind.as_str() {
        "local" => local::down(&p.cluster, chart.dry_run),
        "aws" => cloud::aws::down(&p, &chart, &d.expose, d.keep_cluster),
        "gcp" => cloud::gcp::down(&p, &chart, &d.expose, d.keep_cluster),
        other => anyhow::bail!(
            "unknown farm kind {other:?} in {}",
            profile::path().display()
        ),
    }?;
    if !chart.dry_run && !d.keep_cluster {
        let _ = std::fs::remove_file(profile::path());
    }
    Ok(())
}

fn open(id: Option<String>, f: FarmArgs) -> Result<()> {
    let base = f
        .url
        .or_else(|| profile::load().map(|p| p.url))
        .unwrap_or_else(|| "http://localhost:8080".into());
    let url = match id {
        Some(id) => format!("{}/sessions/{id}", base.trim_end_matches('/')),
        None => base,
    };
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    println!("{url}");
    exec::Runner { dry_run: false }.run(opener, &[&url])
}

/// Serves MCP on stdio. stdout carries the protocol, so nothing else may be printed there.
///
/// Without a key it still starts, so MCP clients and directories can list the tools; every tool
/// call then says how to add one. A bad URL still stops it.
fn mcp(f: FarmArgs) -> Result<()> {
    let config = match f.clone().farm() {
        Ok(farm) => hearth_mcp::Config::new(&farm.url, &farm.key)?,
        Err(e) => {
            let url = f
                .url
                .filter(|u| !u.trim().is_empty())
                .or_else(|| profile::load().map(|p| p.url))
                .unwrap_or_else(|| "http://localhost:8080".into());
            let why = format!(
                "This server has no farm key yet ({e:#}). In your MCP client's settings for \
                 `hearth mcp`, set HEARTH_KEY to your team's key (`hearth key` prints it), then \
                 restart the server."
            );
            eprintln!("{why}");
            hearth_mcp::Config::without_key(&url, &why)?
        }
    };
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(hearth_mcp::serve_stdio(config))
}

/// Endpoints of the farm (with pool versions when the farm answers) and a snippet.
fn connect(
    framework: connect::Framework,
    lang: connect::Lang,
    engine: &str,
    farm: FarmArgs,
) -> Result<()> {
    let explicit = farm.url.clone();
    let url = explicit
        .clone()
        .or_else(|| profile::load().map(|p| p.url))
        .unwrap_or_else(|| "http://localhost:8080".into());
    let base = url.trim_end_matches('/');
    let ws = base.replacen("http", "ws", 1);
    println!("Endpoints of {base}");
    println!("  Playwright   {ws}/playwright/<chromium|firefox|webkit>?token=$HEARTH_KEY");
    println!("  CDP          {ws}/cdp/chromium?token=$HEARTH_KEY");
    println!(
        "  WebDriver    {base}/wd/hub   (Selenium and Appium; the key is the basic-auth password)"
    );
    println!("  Web UI       {base}");
    if let Ok(pools) = farm.farm().and_then(|f| f.get("/api/pools")) {
        println!("\nPools");
        for p in pools.as_array().into_iter().flatten() {
            let what = match p["kind"].as_str() {
                Some("device") => format!(
                    "{} {} {}",
                    p["platform"].as_str().unwrap_or(""),
                    p["deviceName"].as_str().unwrap_or(""),
                    p["osVersion"].as_str().unwrap_or("")
                ),
                _ => format!(
                    "{} over {}{}",
                    p["engine"].as_str().unwrap_or(""),
                    p["protocol"].as_str().unwrap_or(""),
                    p["playwrightVersion"]
                        .as_str()
                        .map(|v| format!(" (client Playwright {v}.x)"))
                        .unwrap_or_default()
                ),
            };
            println!("  {:<20} {}", p["name"].as_str().unwrap_or(""), what.trim());
        }
    }
    println!(
        "\nexport HEARTH_KEY=...   # `hearth key` prints it\n\n{}",
        connect::snippet(&url, framework, lang, engine)?
    );
    Ok(())
}
