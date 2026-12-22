//! hearth-agent: makes the Android emulators and iOS simulators on this host available to a Hearth
//! farm. `hearth-agent join <farm> <code>` connects a machine to a farm in one step; after that the
//! farm decides which devices run here. See the crate README for the configuration file.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::serve::ListenerExt;
use clap::{Parser, Subcommand};
use hearth_agent::agent::{Agent, AgentOptions, DeviceFactory};
use hearth_agent::appium::Appium;
use hearth_agent::config::{Config, PlannedDevice};
use hearth_agent::device::Device;
use hearth_agent::gateway::Gateway;
use hearth_agent::model::Platform;
use hearth_agent::{android, server, service};
use hearth_core::telemetry;

#[derive(Debug, Parser)]
#[command(name = "hearth-agent", version)]
struct Cli {
    /// Configuration file (TOML). Default: the one `hearth-agent join` wrote
    /// (~/.config/hearth-agent/agent.toml).
    #[arg(long, short, env = "HEARTH_AGENT_CONFIG", global = true)]
    config: Option<PathBuf>,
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
    /// Connect this machine to a farm with a join code from the farm (Hosts → Add a Mac, or
    /// `hearth hosts add`), save the settings, and start the agent as a login service.
    Join {
        /// The farm's URL, e.g. https://hearth.example.com
        farm: String,
        /// The one-time join code (hj_...).
        code: String,
        /// The URL the farm uses to call this agent. Default: this machine's address on the
        /// network it uses to reach the farm.
        #[arg(long)]
        advertise: Option<String>,
        /// The port the agent listens on.
        #[arg(long, default_value_t = 4800)]
        port: u16,
        /// Only write the settings; start the agent yourself with `hearth-agent run`.
        #[arg(long)]
        no_service: bool,
    },
    /// Stop the login service and remove it. Add --purge to also delete the settings and the
    /// simulators this agent made.
    Uninstall {
        #[arg(long)]
        purge: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    telemetry::init_logging("hearth-agent");
    let cli = Cli::parse();
    let config_path = match cli.config.clone() {
        Some(p) => p,
        None => service::default_config_path()?,
    };
    match cli.command {
        Some(Command::Join {
            farm,
            code,
            advertise,
            port,
            no_service,
        }) => return join(&config_path, &farm, &code, advertise, port, no_service).await,
        Some(Command::Uninstall { purge }) => return uninstall(&config_path, purge).await,
        _ => {}
    }
    if !config_path.exists() && cli.config.is_none() {
        anyhow::bail!(
            "no settings at {}: connect this machine with `hearth-agent join <farm-url> <join-code>` (get a code from the farm: Hosts → Add a Mac), or pass --config",
            config_path.display()
        );
    }
    let mut cfg = Config::load(&config_path)?;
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
        Command::Join { .. } | Command::Uninstall { .. } => unreachable!("handled above"),
    }
}

async fn run(cfg: Config) -> Result<()> {
    let token = cfg.token()?;
    let log_dir = cfg.work_dir.join("logs");
    tokio::fs::create_dir_all(&log_dir)
        .await
        .with_context(|| format!("creating {}", log_dir.display()))?;
    let gateway = Gateway::new(&cfg.gateway_url, &token)?;
    let opts = AgentOptions {
        host: cfg.host.clone(),
        agent_url: cfg.agent_url.clone(),
        work_dir: cfg.work_dir.clone(),
        heartbeat: Duration::from_secs(cfg.heartbeat_secs.max(1)),
        app_cache_entries: cfg.app_cache_entries,
        recover_every: Duration::from_secs(120),
    };
    let agent = if cfg.managed {
        let factory = Arc::new(Factory::new(&cfg, &log_dir));
        Agent::managed(opts, gateway, factory, cfg.ports)
    } else {
        let devices = build_devices(&cfg, &log_dir).await?;
        Agent::new(opts, gateway, devices)
    };
    let listener = tokio::net::TcpListener::bind(&cfg.listen)
        .await
        .with_context(|| format!("listening on {}", cfg.listen))?;
    tracing::info!(
        listen = %cfg.listen,
        host = %cfg.host,
        farm = %cfg.gateway_url,
        devices = if cfg.managed { "from the farm".to_string() } else { cfg.plan().len().to_string() },
        "agent up"
    );
    agent.start();
    // Commands and events are small messages; without this Nagle's algorithm can hold one back
    // until the peer acknowledges the previous one.
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    axum::serve(listener, server::router(agent.clone()))
        .with_graceful_shutdown(stop_signal())
        .await?;
    tracing::info!("stopping devices");
    agent.shutdown().await;
    Ok(())
}

/// Builds devices: for the config file's fixed list, and for the farm's plan.
struct Factory {
    cfg: Config,
    log_dir: PathBuf,
    #[cfg(target_os = "macos")]
    goldens: hearth_agent::ios::golden::Goldens,
}

impl Factory {
    fn new(cfg: &Config, log_dir: &std::path::Path) -> Self {
        Self {
            cfg: cfg.clone(),
            log_dir: log_dir.to_path_buf(),
            #[cfg(target_os = "macos")]
            goldens: hearth_agent::ios::golden::Goldens::default(),
        }
    }

    async fn device(&self, plan: &PlannedDevice, shared_avd: bool) -> Result<Arc<dyn Device>> {
        let cfg = &self.cfg;
        let appium = Appium::new(
            &cfg.appium.bin,
            &cfg.appium.args,
            plan.ports.appium,
            &self.log_dir,
        );
        match plan.group.platform {
            Platform::Android => Ok(Arc::new(android::AndroidDevice::new(
                plan,
                shared_avd,
                &cfg.android,
                appium,
                &self.log_dir,
            )?)),
            #[cfg(target_os = "macos")]
            Platform::Ios => Ok(Arc::new(
                hearth_agent::ios::IosDevice::new(
                    plan,
                    &cfg.ios,
                    &self.goldens,
                    appium,
                    &cfg.work_dir,
                )
                .await
                .with_context(|| format!("setting up {}", plan.id))?,
            )),
            #[cfg(not(target_os = "macos"))]
            Platform::Ios => anyhow::bail!("{}: iOS simulators need macOS", plan.id),
        }
    }
}

#[async_trait::async_trait]
impl DeviceFactory for Factory {
    async fn build(&self, planned: &PlannedDevice) -> Result<Arc<dyn Device>> {
        // The plan can grow at any time, so emulators always run the AVD read-only.
        self.device(planned, true).await
    }

    async fn facts(&self) -> hearth_core::hosts::HostFacts {
        hearth_agent::facts::gather(self.cfg.android.sdk_root.as_deref()).await
    }
}

async fn build_devices(cfg: &Config, log_dir: &std::path::Path) -> Result<Vec<Arc<dyn Device>>> {
    let factory = Factory::new(cfg, log_dir);
    let mut out: Vec<Arc<dyn Device>> = Vec::new();
    for plan in cfg.plan() {
        let shared = plan.group.count > 1;
        out.push(factory.device(&plan, shared).await?);
    }
    Ok(out)
}

/// Default folders for a joined host's scratch space and logs.
fn host_dirs() -> Result<(PathBuf, PathBuf)> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    Ok(if cfg!(target_os = "macos") {
        (
            home.join("Library/Caches/hearth-agent"),
            home.join("Library/Logs/hearth-agent"),
        )
    } else {
        (
            home.join(".cache/hearth-agent"),
            home.join(".cache/hearth-agent/logs"),
        )
    })
}

/// The settings file `join` writes.
fn joined_config(
    farm: &str,
    host: &str,
    agent_url: &str,
    port: u16,
    token_file: &std::path::Path,
    work_dir: &std::path::Path,
) -> Result<String> {
    let mut t = toml::Table::new();
    t.insert("gateway_url".into(), farm.trim_end_matches('/').into());
    t.insert("host".into(), host.into());
    t.insert("agent_url".into(), agent_url.into());
    t.insert("listen".into(), format!("0.0.0.0:{port}").into());
    t.insert(
        "agent_token_file".into(),
        token_file.display().to_string().into(),
    );
    t.insert("work_dir".into(), work_dir.display().to_string().into());
    t.insert("managed".into(), true.into());
    Ok(format!(
        "# Written by `hearth-agent join`. The farm chooses which devices run here (Hosts in the\n\
         # farm's UI, or `hearth hosts plan`). Add [appium], [android], [ios] or [ports] sections to\n\
         # tune them; see the agent README.\n{}",
        toml::to_string(&t)?
    ))
}

async fn join(
    config_path: &std::path::Path,
    farm: &str,
    code: &str,
    advertise: Option<String>,
    port: u16,
    no_service: bool,
) -> Result<()> {
    if !farm.starts_with("http://") && !farm.starts_with("https://") {
        anyhow::bail!("the farm URL must start with http:// or https://");
    }
    let agent_url = match advertise {
        Some(u) => u,
        None => service::advertise_url(farm, port)?,
    };
    println!("Joining {farm} ...");
    let (host, token) = hearth_agent::gateway::join(farm, code).await?;
    let dir = config_path
        .parent()
        .context("the settings path has no folder")?
        .to_path_buf();
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let token_file = dir.join("token");
    write_private(&token_file, &token)?;
    let (work_dir, log_dir) = host_dirs()?;
    let text = joined_config(farm, &host, &agent_url, port, &token_file, &work_dir)?;
    // The file must parse and validate before it is used.
    let cfg: Config = toml::from_str(&text)?;
    cfg.validate()?;
    std::fs::write(config_path, text)
        .with_context(|| format!("writing {}", config_path.display()))?;
    println!("Joined as host {host:?}. The farm will call this agent at {agent_url}.");
    println!("Settings: {}", config_path.display());
    if no_service {
        println!(
            "Start the agent with:\n  hearth-agent --config {} run",
            config_path.display()
        );
    } else {
        let unit = service::install(config_path, &log_dir)?;
        println!("Started the agent as a login service ({}).", unit.display());
        println!("Logs: {}/agent.log", log_dir.display());
    }
    println!(
        "Next: in the farm, open Hosts → {host} and choose which simulators or emulators it runs."
    );
    Ok(())
}

/// Writes a file only this user can read.
fn write_private(path: &std::path::Path, contents: &str) -> Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let _ = std::fs::remove_file(path);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("writing {}", path.display()))?;
    f.write_all(contents.as_bytes())?;
    Ok(())
}

async fn uninstall(config_path: &std::path::Path, purge: bool) -> Result<()> {
    if service::uninstall()? {
        println!("Stopped and removed the login service.");
    } else {
        println!("No login service was installed.");
    }
    if purge {
        if let Some(dir) = config_path.parent().filter(|_| config_path.exists()) {
            let _ = std::fs::remove_file(config_path);
            let _ = std::fs::remove_file(dir.join("token"));
            println!("Removed the settings in {}.", dir.display());
        }
        cleanup(true).await?;
    }
    println!("Remove the host in the farm too (Hosts → Remove, or `hearth hosts remove <name>`).");
    Ok(())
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
