//! The MCP server: tool routing and the instructions agents read on connect.

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool_handler};

use crate::Config;
use crate::client::FarmClient;
use crate::sessions::Sessions;

const INSTRUCTIONS: &str = "\
Tools for a Hearth browser and device farm (real Chrome, Firefox, Android emulators and iOS \
simulators on Kubernetes).
- Start with farm_status to see the team's limit and which pools have free browsers or devices.
- To try a web page yourself: browser_open (returns a session id and a screenshot), then \
browser_navigate, browser_click, browser_type, browser_text, browser_eval, browser_screenshot, \
and always browser_close when done. Selectors are CSS.
- For a mobile app: upload_app (local .apk or simulator .app.zip) gives a hearth:app: ref; \
device_open with it, then device_screenshot, device_tap (points), device_type, device_source, \
and device_close when done.
- Session ids default to the latest session you opened, so you can omit them.
- To connect a test suite to the farm, use connection_info; it never shows the API key.
- list_sessions and get_session find past runs and their recordings; session_screenshot shows \
any running session; stop_session ends one.
- With an admin key, hosts_list and host_show show the Macs that run simulators. To add one: \
host_add gives a join command for the user to paste on the Mac, then host_set_plan chooses its \
simulators. host_drain, host_resume and host_remove (confirm: true) manage them. Ask the user \
before changing hosts.";

/// The Hearth MCP server for one farm and key.
#[derive(Clone)]
pub struct HearthServer {
    pub(crate) farm: FarmClient,
    pub(crate) sessions: Sessions,
    tool_router: ToolRouter<Self>,
}

impl HearthServer {
    /// A server for the farm in `config`. Fails only for a key a header cannot carry.
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        Ok(Self {
            farm: FarmClient::new(config)?,
            sessions: Sessions::default(),
            tool_router: Self::farm_tools()
                + Self::browser_tools()
                + Self::device_tools()
                + Self::host_tools(),
        })
    }

    /// Ends the browser and device sessions this server opened that are still open.
    pub async fn close_open_sessions(&self) {
        self.sessions.close_all(&self.farm).await;
    }

    /// The names of every tool, in `tools/list` order.
    pub fn tool_names(&self) -> Vec<String> {
        self.tool_router
            .list_all()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect()
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for HearthServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("hearth", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}
