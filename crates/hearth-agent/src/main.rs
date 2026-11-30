//! hearth-agent: makes the Android emulators and iOS simulators on this host available to a Hearth
//! farm. See the crate README for the configuration file and the protocol.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use hearth_agent::agent::{Agent, AgentOptions};
use hearth_agent::appium::Appium;
use hearth_agent::config::Config;
use hearth_agent::device::Device;
use hearth_agent::gateway::Gateway;
use hearth_agent::model::Platform;
use hearth_agent::{android, server};
use hearth_core::telemetry;

#[derive(Debug, Parser)]
#[command(name = "hearth-agent", version)]
struct Cli {
    /// Configuration file (TOML).
    #[arg(long, short, env = "HEARTH_AGENT_CONFIG")]
    config: PathBuf,
    /// Overrides `gateway_url`.
    #[arg(long, env = "HEARTH_GATEWAY_URL")]
    gateway_url: Option<String>,
    /// Overrides `host`.
    #[arg(long, env = "HEARTH_AGENT_HOST")]
    host: Option<String>,
    /// Overrides `agent_url`.
    #[arg(long, env = "HEARTH_AGENT_URL")]
    agent_url: Option<String>,
    /// Overrides `listen`.
    #[arg(long, env = "HEARTH_AGENT_LISTEN")]
    listen: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the agent (the default).
    Run,
    /// Delete the simulators this agent created (names starting with `hearth-`).
    Cleanup {
        /// Also delete the golden simulators.
        #[arg(long)]
        goldens: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    telemetry::init("hearth-agent");
    let cli = Cli::parse();
    let mut cfg = Config::load(&cli.config)?;
    if let Some(v) = cli.gateway_url {
        cfg.gateway_url = v;
    }
    if let Some(v) = cli.host {
        cfg.host = v;
    }
    if let Some(v) = cli.agent_url {
        cfg.agent_url = v;
    }
    if let Some(v) = cli.listen {
        cfg.listen = v;
    }
    cfg.validate()?;
    match cli.command.unwrap_or(Command::Run) {
        Command::Run => run(cfg).await,
        Command::Cleanup { goldens } => cleanup(goldens).await,
    }
}

async fn run(cfg: Config) -> Result<()> {
    let token = cfg.token()?;
    let log_dir = cfg.work_dir.join("logs");
    tokio::fs::create_dir_all(&log_dir)
        .await
        .with_context(|| format!("creating {}", log_dir.display()))?;
    let devices = build_devices(&cfg, &log_dir).await?;
    let gateway = Gateway::new(&cfg.gateway_url, &token)?;
    let opts = AgentOptions {
        host: cfg.host.clone(),
        agent_url: cfg.agent_url.clone(),
        work_dir: cfg.work_dir.clone(),
        heartbeat: Duration::from_secs(cfg.heartbeat_secs.max(1)),
        app_cache_entries: cfg.app_cache_entries,
        recover_every: Duration::from_secs(120),
    };
    let agent = Agent::new(opts, gateway, devices);
    let listener = tokio::net::TcpListener::bind(&cfg.listen)
        .await
        .with_context(|| format!("listening on {}", cfg.listen))?;
    tracing::info!(listen = %cfg.listen, host = %cfg.host, devices = cfg.plan().len(), "agent up");
    agent.start();
    axum::serve(listener, server::router(agent.clone()))
        .with_graceful_shutdown(stop_signal())
        .await?;
    tracing::info!("stopping devices");
    agent.shutdown().await;
    Ok(())
}

async fn build_devices(cfg: &Config, log_dir: &std::path::Path) -> Result<Vec<Arc<dyn Device>>> {
    #[cfg(target_os = "macos")]
    let goldens = hearth_agent::ios::golden::Goldens::default();
    let mut out: Vec<Arc<dyn Device>> = Vec::new();
    for plan in cfg.plan() {
        let appium = Appium::new(
            &cfg.appium.bin,
            &cfg.appium.args,
            plan.ports.appium,
            log_dir,
        );
        match plan.group.platform {
            Platform::Android => {
                let shared = plan.group.count > 1;
                let d = android::AndroidDevice::new(&plan, shared, &cfg.android, appium, log_dir)?;
                out.push(Arc::new(d));
            }
            #[cfg(target_os = "macos")]
            Platform::Ios => {
                let d = hearth_agent::ios::IosDevice::new(
                    &plan,
                    &cfg.ios,
                    &goldens,
                    appium,
                    &cfg.work_dir,
                )
                .await
                .with_context(|| format!("setting up {}", plan.id))?;
                out.push(Arc::new(d));
            }
            #[cfg(not(target_os = "macos"))]
            Platform::Ios => anyhow::bail!("{}: iOS simulators need macOS", plan.id),
        }
    }
    Ok(out)
}

#[cfg(target_os = "macos")]
async fn cleanup(goldens: bool) -> Result<()> {
    for d in hearth_agent::ios::cleanup(goldens).await? {
        println!("deleted {d}");
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
async fn cleanup(_goldens: bool) -> Result<()> {
    println!("nothing to clean up: simulators exist only on macOS");
    Ok(())
}

async fn stop_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        _ = ctrl_c => {}
        _ = term => {}
    }
}
