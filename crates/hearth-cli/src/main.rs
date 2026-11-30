//! `hearth`: set up a farm in one command (on this machine, AWS or Google Cloud), and use it.
//!
//! It drives the tools you already have (kind, helm, kubectl, eksctl, gcloud) and prints every
//! command it runs; `--dry-run` prints the plan without running it.

mod cloud;
mod connect;
mod doctor;
mod exec;
mod install;
mod kube;
mod local;
mod profile;
mod remote;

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
    /// Open the web UI in your browser.
    Open(FarmArgs),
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
    /// Print the token a device host's agent uses (hosts are listed under `agents:` in the values).
    AgentToken { host: String },
    /// Apps for device sessions.
    #[command(subcommand)]
    App(AppCmd),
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
        #[arg(long)]
        dry_run: bool,
    },
    /// List teams and their limits.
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
        } => {
            let url = farm
                .url
                .clone()
                .or_else(|| profile::load().map(|p| p.url))
                .unwrap_or_else(|| "http://localhost:8080".into());
            println!(
                "export HEARTH_KEY=...   # `hearth key` prints it\n\n{}",
                connect::snippet(&url, framework, lang, &engine)?
            );
            Ok(())
        }
        Cmd::Open(f) => open(f),
        Cmd::Doctor(f) => doctor::run(f),
        Cmd::Key { team } => {
            println!("{}", kube::team_key(&saved()?, &team)?);
            Ok(())
        }
        Cmd::Keys(KeysCmd::Create {
            team,
            max_sessions,
            dry_run,
        }) => {
            let key =
                kube::create_team_key(&saved()?, &team, max_sessions, exec::Runner { dry_run })?;
            if !dry_run {
                println!(
                    "Team {team} is ready (the farm picks up new keys within a few seconds).\nKey: {key}"
                );
            }
            Ok(())
        }
        Cmd::Keys(KeysCmd::List) => {
            print!("{}", kube::list_teams(&saved()?)?);
            Ok(())
        }
        Cmd::AgentToken { host } => {
            println!("{}", kube::agent_token(&saved()?, &host)?);
            Ok(())
        }
        Cmd::App(AppCmd::Upload { file, farm }) => remote::upload_app(&farm.farm()?, &file),
        Cmd::App(AppCmd::List(f)) => remote::apps(&f.farm()?),
    }
}

fn down(d: DownArgs) -> Result<()> {
    let p = saved()?;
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

fn open(f: FarmArgs) -> Result<()> {
    let url = f
        .url
        .or_else(|| profile::load().map(|p| p.url))
        .unwrap_or_else(|| "http://localhost:8080".into());
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    println!("{url}");
    exec::Runner { dry_run: false }.run(opener, &[&url])
}
