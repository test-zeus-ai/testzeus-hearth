//! Reading and writing the farm's Secrets and resources with kubectl.

use anyhow::{Context, Result, bail};

use crate::exec::{Runner, output};
use crate::profile::Profile;

fn kubectl_args<'a>(p: &'a Profile, rest: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["--context", p.context.as_str(), "-n", p.namespace.as_str()];
    args.extend_from_slice(rest);
    args
}

/// A field of a Secret, decoded.
pub fn secret_value(p: &Profile, secret: &str, field: &str) -> Result<String> {
    let path = format!("jsonpath={{.data.{field}}}");
    let out = output(
        "kubectl",
        &kubectl_args(p, &["get", "secret", secret, "-o", &path]),
    )
    .with_context(|| format!("cannot read Secret {secret}"))?;
    decode_base64(out.trim()).with_context(|| format!("Secret {secret} is not valid base64"))
}

pub fn team_key(p: &Profile, team: &str) -> Result<String> {
    secret_value(p, &format!("{}-key-{team}", p.release), "key")
        .with_context(|| format!("no key for team {team:?}"))
}

pub fn agent_token(p: &Profile, host: &str) -> Result<String> {
    secret_value(p, &format!("{}-agent-{host}", p.release), "token").with_context(|| {
        format!("no agent token for host {host:?}; add it under `agents:` in the chart values")
    })
}

/// Creates a team (or updates its limit) and gives it a new key. Prints the key once.
pub fn create_team_key(
    p: &Profile,
    team: &str,
    max_sessions: u32,
    admin: bool,
    runner: Runner,
) -> Result<String> {
    if team.is_empty()
        || !team
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        bail!("team names are lowercase letters, digits and '-'");
    }
    let key = format!("hth_{}", random_hex(32)?);
    let manifest = format!(
        "apiVersion: hearth.testzeus.com/v1alpha1\nkind: Team\nmetadata:\n  name: {team}\nspec:\n  maxSessions: {max_sessions}\n  admin: {admin}\n---\n\
         apiVersion: v1\nkind: Secret\nmetadata:\n  name: {}-key-{team}\n  labels:\n    hearth.testzeus.com/team: {team}\ntype: Opaque\nstringData:\n  key: {key}\n",
        p.release
    );
    // Piped to kubectl, never written to disk: it holds the key.
    let args = kubectl_args(p, &["apply", "-f", "-"]);
    eprintln!(
        "$ kubectl {} < (Team and key Secret for {team})",
        args.join(" ")
    );
    if runner.dry_run {
        return Ok(String::new());
    }
    let mut child = std::process::Command::new("kubectl")
        .args(&args)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .context("cannot run kubectl")?;
    std::io::Write::write_all(
        child.stdin.as_mut().context("no stdin")?,
        manifest.as_bytes(),
    )?;
    drop(child.stdin.take());
    if !child.wait()?.success() {
        bail!("kubectl apply failed");
    }
    Ok(key)
}

/// Whether a team exists and is an admin team. Unknown teams (or no access) are not.
pub fn team_is_admin(p: &Profile, team: &str) -> bool {
    output(
        "kubectl",
        &kubectl_args(
            p,
            &[
                "get",
                "teams.hearth.testzeus.com",
                team,
                "-o",
                "jsonpath={.spec.admin}",
            ],
        ),
    )
    .is_ok_and(|v| v.trim() == "true")
}

/// Teams, their limits and admins.
pub fn list_teams(p: &Profile) -> Result<String> {
    output(
        "kubectl",
        &kubectl_args(
            p,
            &[
                "get",
                "teams.hearth.testzeus.com",
                "-o",
                "custom-columns=TEAM:.metadata.name,MAX SESSIONS:.spec.maxSessions,ADMIN:.spec.admin",
            ],
        ),
    )
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    let mut f = std::fs::File::open("/dev/urandom").context("no /dev/urandom")?;
    std::io::Read::read_exact(&mut f, &mut buf)?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn decode_base64(s: &str) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_kubectl_base64() {
        assert_eq!(decode_base64("aHRoX2FiYw==").as_deref(), Some("hth_abc"));
        assert_eq!(decode_base64("!!"), None);
    }

    #[test]
    fn random_keys_are_long_hex() {
        let k = random_hex(32).unwrap();
        assert_eq!(k.len(), 64);
        assert!(k.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
