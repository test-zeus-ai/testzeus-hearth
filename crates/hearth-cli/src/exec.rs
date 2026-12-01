//! Running the tools `hearth` drives (kind, helm, kubectl, eksctl, gcloud, aws). Every command is
//! printed before it runs; with `--dry-run` it is only printed, so a plan can be reviewed first.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

/// One thing a setup does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Run a program with arguments.
    Run(String, Vec<String>),
    /// Run a shell pipeline (used only for `helm show crds | kubectl apply`).
    Shell(String),
    /// Write a generated file (a cluster config).
    Write(PathBuf, String),
    /// Say something to the person running it.
    Note(String),
}

pub fn run_step(cmd: &str, args: &[&str]) -> Step {
    Step::Run(
        cmd.to_string(),
        args.iter().map(|s| s.to_string()).collect(),
    )
}

#[derive(Debug, Clone, Copy)]
pub struct Runner {
    pub dry_run: bool,
}

impl Runner {
    pub fn execute(&self, steps: &[Step]) -> Result<()> {
        for step in steps {
            self.one(step)?;
        }
        Ok(())
    }

    fn one(&self, step: &Step) -> Result<()> {
        match step {
            Step::Run(cmd, args) => {
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                self.run(cmd, &refs)
            }
            Step::Shell(line) => self.run("sh", &["-c", line]),
            Step::Write(path, content) => {
                eprintln!("# write {}", path.display());
                if self.dry_run {
                    eprintln!("{content}");
                    return Ok(());
                }
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(path, content)
                    .with_context(|| format!("cannot write {}", path.display()))
            }
            Step::Note(text) => {
                eprintln!("# {text}");
                Ok(())
            }
        }
    }

    /// Runs a command, failing if it fails.
    pub fn run(&self, cmd: &str, args: &[&str]) -> Result<()> {
        eprintln!("$ {cmd} {}", shell_words(args));
        if self.dry_run {
            return Ok(());
        }
        let status = Command::new(cmd)
            .args(args)
            .status()
            .with_context(|| format!("cannot run {cmd}; is it installed?"))?;
        if !status.success() {
            bail!("{cmd} failed ({status})");
        }
        Ok(())
    }
}

fn shell_words(args: &[&str]) -> String {
    args.iter()
        .map(|a| {
            if a.is_empty() || a.contains([' ', '"', '\'', '{', '}', '$', '|']) {
                format!("'{}'", a.replace('\'', "'\\''"))
            } else {
                a.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Runs a read-only command and returns its output (never skipped by `--dry-run`).
pub fn output(cmd: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(cmd)
        .args(args)
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("cannot run {cmd}; is it installed?"))?;
    if !out.status.success() {
        bail!(
            "{cmd} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// True if a program can be started.
pub fn installed(cmd: &str) -> bool {
    Command::new(cmd)
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
        || Command::new(cmd)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
}

/// Fails with a helpful message when required tools are missing (skipped for dry runs).
pub fn require(tools: &[&str], dry_run: bool) -> Result<()> {
    if dry_run {
        return Ok(());
    }
    let missing: Vec<&str> = tools.iter().copied().filter(|t| !installed(t)).collect();
    if !missing.is_empty() {
        bail!(
            "missing tools: {}; see https://test-zeus-ai.github.io/testzeus-hearth/guide/install/",
            missing.join(", ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_arguments_that_need_it() {
        assert_eq!(
            shell_words(&["a", "b c", "x{y}", "it's"]),
            "a 'b c' 'x{y}' 'it'\\''s'"
        );
    }

    #[test]
    fn dry_run_does_nothing() {
        let r = Runner { dry_run: true };
        r.execute(&[
            run_step("definitely-not-a-real-binary", &["x"]),
            Step::Note("hi".into()),
        ])
        .unwrap();
    }
}
