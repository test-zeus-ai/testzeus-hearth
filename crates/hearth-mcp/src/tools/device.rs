//! Driving an Android emulator or iOS simulator on the farm over Appium W3C.

use reqwest::Method;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::{tool, tool_router};
use serde_json::json;

use crate::client::{FarmError, FarmResult};
use crate::output::{finish, image, json as json_block, text};
use crate::params::{DeviceOpenArgs, DeviceTypeArgs, OptionalSessionArgs, TapArgs};
use crate::server::HearthServer;
use crate::sessions::Kind;
use crate::webdriver as wd;

const APP_PREFIX: &str = "hearth:app:";

#[tool_router(router = device_tools, vis = "pub(crate)")]
impl HearthServer {
    #[tool(
        title = "Open device",
        description = "Open an Android emulator or iOS simulator on the farm, optionally \
                          with an uploaded app (hearth:app: ref from upload_app). Answers the \
                          session id and a screenshot. Can take minutes while a device is \
                          prepared. Close it with device_close when done.",
        annotations(
            title = "Open device",
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn device_open(&self, Parameters(args): Parameters<DeviceOpenArgs>) -> CallToolResult {
        finish(self.open_device(args).await)
    }

    #[tool(
        title = "Tap screen",
        description = "Tap the device screen at (x, y) in points. Screenshots are in \
                          pixels: divide by the screen scale (often 2 or 3) to get points.",
        annotations(
            title = "Tap screen",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = true
        )
    )]
    async fn device_tap(&self, Parameters(args): Parameters<TapArgs>) -> CallToolResult {
        let outcome = async {
            if !(args.x.is_finite() && args.y.is_finite() && args.x >= 0.0 && args.y >= 0.0) {
                return Err(FarmError::Invalid(
                    "x and y must be points on the screen".into(),
                ));
            }
            let id = self
                .sessions
                .resolve(Kind::Device, args.session_id.as_deref())?;
            let body = wd::tap_actions(args.x, args.y);
            wd::command(&self.farm, &id, Method::POST, "/actions", Some(body)).await?;
            Ok(vec![text(format!("Tapped ({}, {}).", args.x, args.y))])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Type on device",
        description = "Type text into the focused field on the device (tap the field first).",
        annotations(
            title = "Type on device",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = true
        )
    )]
    async fn device_type(&self, Parameters(args): Parameters<DeviceTypeArgs>) -> CallToolResult {
        let outcome = async {
            let id = self
                .sessions
                .resolve(Kind::Device, args.session_id.as_deref())?;
            let body = wd::key_actions(&args.text);
            wd::command(&self.farm, &id, Method::POST, "/actions", Some(body)).await?;
            Ok(vec![text(format!(
                "Typed {} characters.",
                args.text.chars().count()
            ))])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Device screenshot",
        description = "A PNG screenshot of the device screen.",
        annotations(
            title = "Device screenshot",
            read_only_hint = true,
            open_world_hint = false
        )
    )]
    async fn device_screenshot(
        &self,
        Parameters(args): Parameters<OptionalSessionArgs>,
    ) -> CallToolResult {
        let outcome = async {
            let id = self
                .sessions
                .resolve(Kind::Device, args.session_id.as_deref())?;
            Ok(vec![image(
                wd::screenshot(&self.farm, &id, None).await?,
                "image/png",
            )])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Device UI tree",
        description = "The device's UI hierarchy as XML (Appium page source), truncated to \
                       20 kB. Use it to find elements, labels and their bounds.",
        annotations(
            title = "Device UI tree",
            read_only_hint = true,
            open_world_hint = false
        )
    )]
    async fn device_source(
        &self,
        Parameters(args): Parameters<OptionalSessionArgs>,
    ) -> CallToolResult {
        let outcome = async {
            let id = self
                .sessions
                .resolve(Kind::Device, args.session_id.as_deref())?;
            let value = wd::command(&self.farm, &id, Method::GET, "/source", None).await?;
            Ok(vec![text(value.as_str().unwrap_or_default())])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Close device",
        description = "Close the device session; the farm resets the device for the next user. \
                       Its recording and device log stay on the session (see get_session).",
        annotations(
            title = "Close device",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn device_close(
        &self,
        Parameters(args): Parameters<OptionalSessionArgs>,
    ) -> CallToolResult {
        finish(
            self.close_session(Kind::Device, args.session_id.as_deref())
                .await,
        )
    }
}

impl HearthServer {
    async fn open_device(&self, args: DeviceOpenArgs) -> FarmResult<Vec<ContentBlock>> {
        let app = args.app.as_deref().map(str::trim).filter(|a| !a.is_empty());
        if let Some(app) = app {
            check_app_ref(app)?;
        }
        let caps = wd::device_caps(args.platform, args.pool.as_deref(), app);
        let id = wd::open(&self.farm, caps).await?;
        self.sessions.add(&id, Kind::Device);
        let info = json!({
            "sessionId": id,
            "platform": args.platform.platform_name(),
            "app": app,
            "liveView": self.live_view(&id),
        });
        let png = wd::screenshot(&self.farm, &id, None).await?;
        Ok(vec![json_block(&info), image(png, "image/png")])
    }
}

/// Devices only install apps uploaded to the farm, referenced by hash.
pub fn check_app_ref(app: &str) -> FarmResult<()> {
    let hash = app.strip_prefix(APP_PREFIX).unwrap_or_default();
    if !hash.is_empty() && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(());
    }
    Err(FarmError::Invalid(format!(
        "{app:?} is not an app reference; upload the app with upload_app and pass its \
         hearth:app:<sha256> ref"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_refs_must_be_farm_hashes() {
        assert!(check_app_ref("hearth:app:9f2cab01").is_ok());
        for bad in [
            "https://x/app.apk",
            "hearth:app:",
            "hearth:app:../x",
            "/tmp/a.apk",
        ] {
            assert!(check_app_ref(bad).is_err(), "{bad}");
        }
    }
}
