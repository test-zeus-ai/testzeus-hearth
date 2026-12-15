//! Host tools: the Macs (and Linux hosts) that run simulators and emulators. They need an admin
//! team's key; other keys get `not_admin`.

use reqwest::Method;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::{tool, tool_router};
use serde_json::{Value, json};

use crate::client::{FarmError, FarmResult};
use crate::output::{finish, json as json_block};
use crate::params::{HostAddArgs, HostArgs, HostPlanArgs, HostRemoveArgs, PlanDevice};
use crate::server::HearthServer;

#[tool_router(router = host_tools, vis = "pub(crate)")]
impl HearthServer {
    #[tool(
        title = "List hosts",
        description = "List the farm's device hosts (Macs, Linux hosts): status (waiting, \
                       online, offline, draining, drained), device plan, busy devices, capacity, \
                       and whether the farm can reach each one. Needs an admin key.",
        annotations(title = "List hosts", read_only_hint = true, open_world_hint = false)
    )]
    async fn hosts_list(&self) -> CallToolResult {
        finish(
            self.farm
                .get_json("/api/hosts")
                .await
                .map(|v| vec![json_block(&v)]),
        )
    }

    #[tool(
        title = "Show host",
        description = "One host in full: machine facts (cores, memory, Xcode, installed iOS \
                       runtimes and device types, Android AVDs), plan, devices, reachability. \
                       Use the facts to choose devices for host_set_plan.",
        annotations(title = "Show host", read_only_hint = true, open_world_hint = false)
    )]
    async fn host_show(&self, Parameters(args): Parameters<HostArgs>) -> CallToolResult {
        let outcome = async {
            let path = host_path(&args.name, "")?;
            Ok(vec![json_block(&self.farm.get_json(&path).await?)])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Add host",
        description = "Add a host (a Mac for iOS simulators) and get the one-line join command \
                       to run in Terminal on that machine. The code works once and expires in an \
                       hour. Show the command to the user; do not store it. `like` copies another \
                       host's devices. Ask the user before adding hosts.",
        annotations(
            title = "Add host",
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn host_add(&self, Parameters(args): Parameters<HostAddArgs>) -> CallToolResult {
        let outcome = async {
            check_name(&args.name)?;
            let mut body = json!({ "name": args.name });
            if let Some(like) = args.like.filter(|l| !l.trim().is_empty()) {
                body["like"] = json!(like.trim());
            }
            let answer = self
                .farm
                .send_json(Method::POST, "/api/hosts", &body)
                .await?;
            Ok(vec![json_block(&join_answer(self.farm.base(), &answer))])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Set host devices",
        description = "Set the devices a host runs; replaces its whole plan. Each line is an \
                       existing pool with a count, or platform ios with device_type and runtime \
                       (as host_show reports them), or platform android with avd. The farm refuses \
                       plans larger than the host's capacity. Ask the user first.",
        annotations(
            title = "Set host devices",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn host_set_plan(&self, Parameters(args): Parameters<HostPlanArgs>) -> CallToolResult {
        let outcome = async {
            let path = host_path(&args.name, "/plan")?;
            check_plan(&args.devices)?;
            let body = json!({ "devices": args.devices });
            let host = self.farm.send_json(Method::PUT, &path, &body).await?;
            Ok(vec![json_block(&host)])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Drain host",
        description = "Drain a host: no new sessions; running ones finish. Its status becomes \
                       `drained` when it is safe to switch off.",
        annotations(
            title = "Drain host",
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn host_drain(&self, Parameters(args): Parameters<HostArgs>) -> CallToolResult {
        finish(self.host_action(&args.name, "/drain").await)
    }

    #[tool(
        title = "Resume host",
        description = "Resume a drained host: it takes sessions again.",
        annotations(
            title = "Resume host",
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn host_resume(&self, Parameters(args): Parameters<HostArgs>) -> CallToolResult {
        finish(self.host_action(&args.name, "/resume").await)
    }

    #[tool(
        title = "Remove host",
        description = "Remove a host: revokes its token and stops sessions still running on it \
                       (drain first to let them finish). Needs confirm: true, after the user said \
                       yes.",
        annotations(
            title = "Remove host",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn host_remove(&self, Parameters(args): Parameters<HostRemoveArgs>) -> CallToolResult {
        let outcome = async {
            let path = host_path(&args.name, "")?;
            if !args.confirm {
                return Err(FarmError::Invalid(format!(
                    "removing {} stops its running sessions and revokes its token; ask the user, \
                     then call again with confirm: true",
                    args.name
                )));
            }
            Ok(vec![json_block(&self.farm.delete(&path).await?)])
        };
        finish(outcome.await)
    }
}

impl HearthServer {
    async fn host_action(&self, name: &str, action: &str) -> FarmResult<Vec<ContentBlock>> {
        let path = host_path(name, action)?;
        let host = self.farm.send_json(Method::POST, &path, &json!({})).await?;
        Ok(vec![json_block(&host)])
    }
}

/// Host names as the farm makes them: 1 to 48 lowercase letters, digits and '-'.
pub fn check_name(name: &str) -> FarmResult<&str> {
    let ok = (1..=48).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(name)
    } else {
        Err(FarmError::Invalid(format!(
            "{name:?} is not a host name: 1 to 48 lowercase letters, digits and '-'"
        )))
    }
}

fn host_path(name: &str, rest: &str) -> FarmResult<String> {
    Ok(format!("/api/hosts/{}{rest}", check_name(name.trim())?))
}

/// Catches plan lines the farm would refuse, with a message the agent can act on.
pub fn check_plan(lines: &[PlanDevice]) -> FarmResult<()> {
    for l in lines {
        if l.count == 0 || l.count > 100 {
            return Err(FarmError::Invalid(
                "count must be 1 to 100 (leave a line out to remove those devices)".into(),
            ));
        }
        if l.platform.is_none() && l.pool.is_none() {
            return Err(FarmError::Invalid(
                "each line needs pool, or platform with device_type and runtime (ios) or avd \
                 (android)"
                    .into(),
            ));
        }
    }
    Ok(())
}

/// The join answer with the command to paste on the Mac.
pub fn join_answer(base: &str, answer: &Value) -> Value {
    let code = answer.get("joinCode").and_then(Value::as_str).unwrap_or("");
    json!({
        "host": answer.get("host"),
        "joinCommand": format!("curl -fsSL {base}/join.sh | sh -s -- {base} {code}"),
        "expiresMs": answer.get("expiresMs"),
        "next": "Run joinCommand in Terminal on the Mac (once, within an hour). Then host_show to \
                 see what it can run, and host_set_plan to choose its simulators.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::Platform;

    fn line(platform: Option<Platform>, pool: Option<&str>, count: u16) -> PlanDevice {
        PlanDevice {
            pool: pool.map(String::from),
            platform,
            device_type: None,
            runtime: None,
            avd: None,
            count,
        }
    }

    #[test]
    fn host_names_follow_the_farm_rules() {
        assert!(check_name("mac-mini-3").is_ok());
        for bad in ["", "Mac", "a/b", "../x", &"a".repeat(49)] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn plan_lines_are_checked() {
        assert!(check_plan(&[line(Some(Platform::Ios), None, 2)]).is_ok());
        assert!(check_plan(&[line(None, Some("pixels"), 1)]).is_ok());
        assert!(check_plan(&[]).is_ok());
        assert!(check_plan(&[line(None, None, 1)]).is_err());
        assert!(check_plan(&[line(None, Some("p"), 0)]).is_err());
    }

    #[test]
    fn the_join_answer_carries_one_command() {
        let v = join_answer(
            "https://farm.test",
            &json!({"host": "mac-2", "joinCode": "hj_x", "expiresMs": 5}),
        );
        assert_eq!(
            v["joinCommand"],
            "curl -fsSL https://farm.test/join.sh | sh -s -- https://farm.test hj_x"
        );
        assert_eq!(v["host"], "mac-2");
        assert!(v.get("joinCode").is_none());
    }
}
