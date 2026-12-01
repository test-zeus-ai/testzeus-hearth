//! `hearth hosts`: add Macs (and Linux hosts) to the farm, choose what they run, drain and remove
//! them. Needs an admin team's key.

pub mod detail;
pub mod spec;
pub mod view;

use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde_json::{Value, json};

use crate::profile::FarmArgs;
use crate::remote::{Farm, now_ms};

#[derive(Debug, Subcommand)]
pub enum HostsCmd {
    /// Hosts, their status, devices and capacity (the default).
    List {
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// One host: machine facts, plan, devices and whether the farm can reach it.
    Show {
        name: String,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Add a host and print the one line to paste on it.
    Add {
        /// 1 to 48 lowercase letters, digits and '-', like mac-mini-3.
        name: String,
        /// Run the same devices as this host ("another Mac like mac-1").
        #[arg(long)]
        like: Option<String>,
        /// Wait until the Mac has joined, then show what it can run.
        #[arg(long)]
        wait: bool,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// A new join code and command, to connect the machine again (or a replacement).
    #[command(visible_alias = "reconnect")]
    JoinCode {
        name: String,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Set the devices a host runs; replaces its whole plan.
    ///
    /// Each SPEC is "iPhone 17@iOS 27.2=3", "iPad Air 11-inch (M4)@27.2" (one device),
    /// android:Pixel_8_API_35=2, or pool:<pool>=N. Add " as <pool>" to name a new pool.
    Plan {
        name: String,
        #[arg(value_name = "SPEC", required_unless_present = "clear")]
        specs: Vec<String>,
        /// An empty plan: the host's devices are removed (busy ones after their session).
        #[arg(long, conflicts_with = "specs")]
        clear: bool,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// What a host can run (iOS runtimes, device types, Android AVDs), as lines for `plan`.
    Devices {
        name: String,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Take no new sessions on a host; running ones finish. `drained` means safe to switch off.
    Drain {
        name: String,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Take sessions again after a drain.
    Resume {
        name: String,
        #[command(flatten)]
        farm: FarmArgs,
    },
    /// Remove a host: its token is revoked and running sessions on it are stopped.
    Remove {
        name: String,
        /// Do not ask, even when sessions are running on it.
        #[arg(long, short)]
        yes: bool,
        #[command(flatten)]
        farm: FarmArgs,
    },
}

pub fn run(cmd: Option<HostsCmd>, default_farm: FarmArgs) -> Result<()> {
    let cmd = cmd.unwrap_or(HostsCmd::List {
        json: false,
        farm: default_farm,
    });
    match cmd {
        HostsCmd::List { json, farm } => list(&farm.farm()?, json),
        HostsCmd::Show { name, json, farm } => show(&farm.farm()?, &name, json),
        HostsCmd::Add {
            name,
            like,
            wait,
            farm,
        } => add(&farm.farm()?, &name, like.as_deref(), wait),
        HostsCmd::JoinCode { name, farm } => join_code(&farm.farm()?, &name),
        HostsCmd::Plan {
            name,
            specs,
            clear,
            farm,
        } => plan(&farm.farm()?, &name, &specs, clear),
        HostsCmd::Devices { name, farm } => {
            print!("{}", detail::runnable(&host(&farm.farm()?, &name)?));
            Ok(())
        }
        HostsCmd::Drain { name, farm } => {
            let h = farm.farm()?.post(&path(&name, "/drain")?, None)?;
            println!(
                "{} is draining: no new sessions; running ones finish.",
                name
            );
            println!("It shows `drained` in `hearth hosts` when it is safe to switch off.");
            print_status(&h);
            Ok(())
        }
        HostsCmd::Resume { name, farm } => {
            let h = farm.farm()?.post(&path(&name, "/resume")?, None)?;
            println!("{name} takes sessions again.");
            print_status(&h);
            Ok(())
        }
        HostsCmd::Remove { name, yes, farm } => remove(&farm.farm()?, &name, yes),
    }
}

/// `/api/hosts/<name><rest>`, refusing names the farm would never have made.
fn path(name: &str, rest: &str) -> Result<String> {
    if !spec::valid_name(name) {
        bail!("{name:?} is not a host name: hosts are lowercase letters, digits and '-'");
    }
    Ok(format!("/api/hosts/{name}{rest}"))
}

fn host(farm: &Farm, name: &str) -> Result<Value> {
    farm.get(&path(name, "")?)
}

/// The farm's error, with a hint when the gateway predates host management.
fn hosts_call<T>(r: Result<T>) -> Result<T> {
    r.map_err(|e| {
        let msg = e.to_string();
        if msg.contains("(404") && msg.contains("route") {
            e.context("this farm's gateway has no host management yet; upgrade the chart")
        } else {
            e
        }
    })
}

fn print_status(h: &Value) {
    println!(
        "Status: {}{}",
        h["status"].as_str().unwrap_or("?"),
        match h["busy"].as_u64() {
            Some(n) if n > 0 => format!(", {n} busy"),
            _ => String::new(),
        }
    );
}

fn list(farm: &Farm, json: bool) -> Result<()> {
    let hosts = hosts_call(farm.get("/api/hosts"))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&hosts)?);
        return Ok(());
    }
    print!("{}", view::table(now_ms(), &hosts));
    Ok(())
}

fn show(farm: &Farm, name: &str, json: bool) -> Result<()> {
    let h = host(farm, name)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&h)?);
        return Ok(());
    }
    print!("{}", detail::detail(now_ms(), &h));
    Ok(())
}

fn print_join(farm: &Farm, answer: &Value) {
    let name = answer["host"].as_str().unwrap_or("");
    let code = answer["joinCode"].as_str().unwrap_or("");
    let expires = answer["expiresMs"].as_u64().unwrap_or(0);
    println!(
        "On the Mac, paste this line in Terminal (it works once and expires {}):\n",
        view::until(now_ms(), expires)
    );
    println!("  {}\n", view::join_command(&farm.url, code));
    println!(
        "It installs hearth-agent if needed and starts it as a login service of that user. If \
         the farm reaches the Mac by another address, add `--advertise http://<mac-address>:4800`."
    );
    if view::is_loopback(&farm.url) {
        println!(
            "Note: {} only works on this machine. For a Mac elsewhere, use the farm's address \
             (--url or HEARTH_URL) and run `hearth hosts join-code {name}`.",
            farm.url
        );
    }
}

fn add(farm: &Farm, name: &str, like: Option<&str>, wait: bool) -> Result<()> {
    if !spec::valid_name(name) {
        bail!("host names are 1-48 lowercase letters, digits and '-', like mac-mini-3");
    }
    let mut body = json!({ "name": name });
    if let Some(other) = like {
        body["like"] = json!(other);
    }
    let answer = hosts_call(farm.post("/api/hosts", Some(&body)))?;
    println!("Host {name} added.\n");
    print_join(farm, &answer);
    match like {
        Some(other) => println!(
            "\nOnce it joins, it runs the same devices as {other}. Change them with \
             `hearth hosts plan {name} ...`."
        ),
        None => println!(
            "\nOnce it joins, choose its simulators:\n  hearth hosts devices {name}      # what \
             the Mac can run\n  hearth hosts plan {name} \"iPhone 17@iOS 27.2=2\""
        ),
    }
    if wait {
        let until = answer["expiresMs"].as_u64().unwrap_or(0);
        wait_for_join(farm, name, until)?;
    }
    Ok(())
}

fn wait_for_join(farm: &Farm, name: &str, until_ms: u64) -> Result<()> {
    eprintln!("\nWaiting for {name} to join (Ctrl-C to stop waiting; the code stays valid)...");
    loop {
        let h = host(farm, name)?;
        if h["status"] != "waiting" && h["facts"].is_object() {
            let f = &h["facts"];
            println!(
                "\n{name} joined: {} {}, {} cores, {} GB, Xcode {}; room for about {} devices.\n",
                f["os"].as_str().unwrap_or(""),
                f["arch"].as_str().unwrap_or(""),
                f["cpus"].as_u64().unwrap_or(0),
                f["memoryMb"].as_u64().unwrap_or(0) / 1024,
                detail::xcode(f),
                h["capacity"].as_u64().unwrap_or(0)
            );
            print!("{}", detail::runnable(&h));
            return Ok(());
        }
        if now_ms() > until_ms {
            bail!("the join code expired; make a new one with `hearth hosts join-code {name}`");
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

fn join_code(farm: &Farm, name: &str) -> Result<()> {
    let answer = farm.post(&path(name, "/join-code")?, None)?;
    println!(
        "New join code for {name}. The agent running now keeps working until the new one joins.\n"
    );
    print_join(farm, &answer);
    Ok(())
}

fn plan(farm: &Farm, name: &str, specs: &[String], clear: bool) -> Result<()> {
    let lines = if clear {
        Vec::new()
    } else {
        spec::parse_all(specs)?
    };
    let h = farm.put(&path(name, "/plan")?, &json!({ "devices": lines }))?;
    if lines.is_empty() {
        println!("{name} has an empty plan; its devices go away (busy ones after their session).");
    } else {
        println!(
            "{name} will run {} ({} of its capacity). The agent makes the devices within a \
             minute; the first iOS simulator of a kind takes a few minutes.",
            view::devices_summary(&h),
            view::capacity_use(&h)
        );
    }
    println!();
    print!("{}", detail::detail(now_ms(), &h));
    Ok(())
}

fn remove(farm: &Farm, name: &str, yes: bool) -> Result<()> {
    let h = host(farm, name)?;
    if h["source"] == "config" {
        bail!("{name} comes from the chart's `agents:` list; remove it there and run helm upgrade");
    }
    let busy = h["busy"].as_u64().unwrap_or(0);
    if busy > 0 && !yes && !confirm(name, busy)? {
        println!("Not removed. `hearth hosts drain {name}` lets running sessions finish first.");
        return Ok(());
    }
    let answer = farm.delete_json(&path(name, "")?)?;
    let stopped = answer["stoppedSessions"].as_u64().unwrap_or(0);
    println!(
        "Removed {name}; its token no longer works and its agent stops its devices within a minute."
    );
    if stopped > 0 {
        println!("{stopped} running session(s) were stopped.");
    }
    println!("To clean up the Mac too, run there: hearth-agent uninstall");
    Ok(())
}

fn confirm(name: &str, busy: u64) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!(
            "{name} has {busy} session(s) running; removing it stops them. Pass --yes to remove \
             anyway, or drain it first with `hearth hosts drain {name}`"
        );
    }
    print!(
        "{name} has {busy} session(s) running; removing it stops them. Drain first to let them \
         finish. Remove anyway? [y/N] "
    );
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .context("cannot read the answer")?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}
