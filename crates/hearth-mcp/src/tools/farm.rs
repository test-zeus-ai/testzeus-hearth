//! Farm-wide tools: status, sessions, screenshots of any session, app uploads, connect help.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::{tool, tool_router};
use serde_json::{Value, json};

use crate::client::{FarmError, FarmResult};
use crate::output::{finish, image, json as json_block, text};
use crate::params::{ConnectionArgs, ListSessionsArgs, SessionArgs, UploadArgs};
use crate::server::HearthServer;
use crate::sessions::check_id;
use crate::{shape, snippets};

#[tool_router(router = farm_tools, vis = "pub(crate)")]
impl HearthServer {
    #[tool(
        title = "Farm status",
        description = "The farm at a glance: your team, running sessions and limit, and every \
                       pool (browser or device) with ready/busy/queued counts. Call this first.",
        annotations(title = "Farm status", read_only_hint = true, open_world_hint = false)
    )]
    async fn farm_status(&self) -> CallToolResult {
        finish(self.status().await)
    }

    #[tool(
        title = "List sessions",
        description = "List your team's sessions, newest first: id, pool, protocol, state, \
                       name, error, artifacts, artifactError (files that were lost; the session \
                       itself may be fine) and webUi (the session's page, to link people to). \
                       Use it to find a past test run.",
        annotations(
            title = "List sessions",
            read_only_hint = true,
            open_world_hint = false
        )
    )]
    async fn list_sessions(
        &self,
        Parameters(args): Parameters<ListSessionsArgs>,
    ) -> CallToolResult {
        let limit = args.limit.unwrap_or(20).clamp(1, 500);
        let mut path = format!("/api/sessions?limit={limit}");
        if let Some(state) = args.state {
            path.push_str(&format!("&state={}", state.as_str()));
        }
        finish(
            self.farm
                .get_json(&path)
                .await
                .map(|v| vec![json_block(&shape::session_list(self.farm.base(), &v))]),
        )
    }

    #[tool(
        title = "Get session",
        description = "One session's details: state, timing, error, the web UI link and \
                       download URLs of its artifacts (video.mp4, device.log, ...).",
        annotations(title = "Get session", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_session(&self, Parameters(args): Parameters<SessionArgs>) -> CallToolResult {
        finish(self.session_detail(&args.session_id).await)
    }

    #[tool(
        title = "Stop session",
        description = "Stop a running session (any protocol). Its recording is kept.",
        annotations(
            title = "Stop session",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn stop_session(&self, Parameters(args): Parameters<SessionArgs>) -> CallToolResult {
        let outcome = async {
            let id = check_id(args.session_id.trim())?;
            self.farm.delete(&format!("/api/sessions/{id}")).await?;
            self.sessions.remove(id);
            Ok(vec![text(format!("Stopping session {id}."))])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Session screenshot",
        description = "The current screen of any running session (Playwright, Selenium or \
                       Appium) as a JPEG image.",
        annotations(
            title = "Session screenshot",
            read_only_hint = true,
            open_world_hint = false
        )
    )]
    async fn session_screenshot(
        &self,
        Parameters(args): Parameters<SessionArgs>,
    ) -> CallToolResult {
        let outcome = async {
            let id = check_id(args.session_id.trim())?;
            let (bytes, _) = self
                .farm
                .get_bytes(&format!("/api/sessions/{id}/live?frame=1"))
                .await?;
            Ok(vec![image(STANDARD.encode(bytes), "image/jpeg")])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Connection info",
        description = "How to point a test suite at this farm: endpoint URLs and a short \
                       snippet for Playwright (js, python, java, dotnet), Selenium (js, python, \
                       java) or Appium (python, js). The key is read from HEARTH_KEY, never shown.",
        annotations(
            title = "Connection info",
            read_only_hint = true,
            open_world_hint = false
        )
    )]
    async fn connection_info(
        &self,
        Parameters(args): Parameters<ConnectionArgs>,
    ) -> CallToolResult {
        let versions = self.playwright_versions().await;
        finish(snippets::connection_info(self.farm.base(), &args, &versions).map(|t| vec![text(t)]))
    }

    #[tool(
        title = "Upload app",
        description = "Upload a local app for device sessions: an Android .apk or an iOS \
                       simulator .app packed as .zip/.app.zip. Answers its hearth:app: ref for \
                       device_open or appium:app. Uploading the same file again is harmless. \
                       The server reads the file from this machine and sends it to the farm; \
                       it refuses anything but .apk and .zip files.",
        annotations(
            title = "Upload app",
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn upload_app(&self, Parameters(args): Parameters<UploadArgs>) -> CallToolResult {
        finish(self.upload(Path::new(args.path.trim())).await)
    }
}

impl HearthServer {
    async fn status(&self) -> FarmResult<Vec<ContentBlock>> {
        let (me, pools) = tokio::try_join!(
            self.farm.get_json("/api/me"),
            self.farm.get_json("/api/pools")
        )?;
        Ok(vec![json_block(&shape::status(&me, &pools))])
    }

    async fn session_detail(&self, id: &str) -> FarmResult<Vec<ContentBlock>> {
        let id = check_id(id.trim())?;
        let s = self.farm.get_json(&format!("/api/sessions/{id}")).await?;
        Ok(vec![json_block(&shape::session_detail(
            self.farm.base(),
            &s,
        ))])
    }

    /// The Playwright versions the farm's pools run, for the connect hint. Best effort.
    async fn playwright_versions(&self) -> Vec<String> {
        let pools = self
            .farm
            .get_json("/api/pools")
            .await
            .unwrap_or(Value::Null);
        let mut versions: Vec<String> = pools
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.get("playwrightVersion").and_then(Value::as_str))
            .map(str::to_owned)
            .collect();
        versions.sort();
        versions.dedup();
        versions
    }

    async fn upload(&self, path: &Path) -> FarmResult<Vec<ContentBlock>> {
        let name = app_file_name(path)?;
        if !path.is_file() {
            return Err(FarmError::Invalid(format!(
                "{} is not a file",
                path.display()
            )));
        }
        let record = self.farm.upload_app(path, &name).await?;
        let reference = record.get("ref").cloned().unwrap_or(Value::Null);
        Ok(vec![json_block(&json!({"ref": reference, "app": record}))])
    }
}

/// The name the farm will accept for an app file: `.apk`, `.zip` or `.app.zip`, plain characters.
pub fn app_file_name(path: &Path) -> FarmResult<String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| FarmError::Invalid(format!("{} has no file name", path.display())))?;
    let lower = name.to_lowercase();
    if !(lower.ends_with(".apk") || lower.ends_with(".zip")) {
        return Err(FarmError::Invalid(
            "apps must be an Android .apk or an iOS simulator .app packed as .zip or .app.zip \
             (.ipa files cannot run on simulators)"
                .into(),
        ));
    }
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_'));
    if !plain {
        return Err(FarmError::Invalid(format!(
            "rename {name:?}: the farm accepts letters, digits, spaces, '.', '-' and '_'"
        )));
    }
    Ok(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_apks_and_zips() {
        assert_eq!(
            app_file_name(Path::new("/x/app-debug.apk")).expect("apk"),
            "app-debug.apk"
        );
        assert!(app_file_name(Path::new("My App.app.zip")).is_ok());
    }

    #[test]
    fn refuses_other_files_and_odd_names() {
        assert!(app_file_name(Path::new("app.ipa")).is_err());
        assert!(app_file_name(Path::new("app(1).apk")).is_err());
        assert!(app_file_name(Path::new("/")).is_err());
    }
}
