//! Driving a real browser on the farm over W3C WebDriver.

use reqwest::Method;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::{tool, tool_router};
use serde_json::{Value, json};

use crate::client::FarmResult;
use crate::output::{finish, image, json as json_block, text};
use crate::params::{
    BrowserOpenArgs, ClickArgs, ElementArgs, EvalArgs, NavigateArgs, OptionalSessionArgs, TypeArgs,
};
use crate::server::HearthServer;
use crate::sessions::Kind;
use crate::webdriver as wd;

/// The WebDriver code of the Enter key.
const ENTER: &str = "\u{E007}";

#[tool_router(router = browser_tools, vis = "pub(crate)")]
impl HearthServer {
    #[tool(
        title = "Open browser",
        description = "Open a real browser (chrome or firefox) on the farm, optionally at a \
                          URL. Answers the session id and a screenshot. Waits while the farm \
                          is full. Close it with browser_close when done.",
        annotations(
            title = "Open browser",
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn browser_open(&self, Parameters(args): Parameters<BrowserOpenArgs>) -> CallToolResult {
        finish(self.open_browser(args).await)
    }

    #[tool(
        title = "Go to URL",
        description = "Go to a URL in the browser session. Answers the page title and URL.",
        annotations(
            title = "Go to URL",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = true
        )
    )]
    async fn browser_navigate(&self, Parameters(args): Parameters<NavigateArgs>) -> CallToolResult {
        let outcome = async {
            let id = self
                .sessions
                .resolve(Kind::Browser, args.session_id.as_deref())?;
            let body = json!({"url": args.url});
            wd::command(&self.farm, &id, Method::POST, "/url", Some(body)).await?;
            Ok(vec![json_block(&wd::page_summary(&self.farm, &id).await?)])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Click element",
        description = "Click the first element matching a CSS selector. Answers the page \
                          title and URL afterwards.",
        annotations(
            title = "Click element",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = true
        )
    )]
    async fn browser_click(&self, Parameters(args): Parameters<ClickArgs>) -> CallToolResult {
        let outcome = async {
            let id = self
                .sessions
                .resolve(Kind::Browser, args.session_id.as_deref())?;
            let el = wd::find_css(&self.farm, &id, &args.selector).await?;
            let path = format!("/element/{el}/click");
            wd::command(&self.farm, &id, Method::POST, &path, None).await?;
            Ok(vec![json_block(&wd::page_summary(&self.farm, &id).await?)])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Type text",
        description = "Type text into the first element matching a CSS selector, \
                          optionally clearing it first and pressing Enter after.",
        annotations(
            title = "Type text",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = true
        )
    )]
    async fn browser_type(&self, Parameters(args): Parameters<TypeArgs>) -> CallToolResult {
        finish(self.type_into(args).await)
    }

    #[tool(
        title = "Read page text",
        description = "The visible text of the page, or of the element matching a CSS \
                       selector. Long text is truncated to 20 kB.",
        annotations(
            title = "Read page text",
            read_only_hint = true,
            open_world_hint = false
        )
    )]
    async fn browser_text(&self, Parameters(args): Parameters<ElementArgs>) -> CallToolResult {
        let outcome = async {
            let id = self
                .sessions
                .resolve(Kind::Browser, args.session_id.as_deref())?;
            let selector = args.selector.as_deref().unwrap_or("body");
            let el = wd::find_css(&self.farm, &id, selector).await?;
            let path = format!("/element/{el}/text");
            let value = wd::command(&self.farm, &id, Method::GET, &path, None).await?;
            Ok(vec![text(value.as_str().unwrap_or_default())])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Browser screenshot",
        description = "A PNG screenshot of the browser's viewport, or of one element by CSS \
                       selector.",
        annotations(
            title = "Browser screenshot",
            read_only_hint = true,
            open_world_hint = false
        )
    )]
    async fn browser_screenshot(
        &self,
        Parameters(args): Parameters<ElementArgs>,
    ) -> CallToolResult {
        let outcome = async {
            let id = self
                .sessions
                .resolve(Kind::Browser, args.session_id.as_deref())?;
            let el = match args.selector.as_deref() {
                Some(s) => Some(wd::find_css(&self.farm, &id, s).await?),
                None => None,
            };
            let png = wd::screenshot(&self.farm, &id, el.as_deref()).await?;
            Ok(vec![image(png, "image/png")])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Run JavaScript",
        description = "Run JavaScript in the page (a function body: use `return` to send a \
                          value back) and answer the result as JSON, truncated to 20 kB. The \
                          script can do anything the page can, such as submit forms.",
        annotations(
            title = "Run JavaScript",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = true
        )
    )]
    async fn browser_eval(&self, Parameters(args): Parameters<EvalArgs>) -> CallToolResult {
        let outcome = async {
            let id = self
                .sessions
                .resolve(Kind::Browser, args.session_id.as_deref())?;
            let body = json!({"script": args.script, "args": args.args});
            let value =
                wd::command(&self.farm, &id, Method::POST, "/execute/sync", Some(body)).await?;
            Ok(vec![json_block(&value)])
        };
        finish(outcome.await)
    }

    #[tool(
        title = "Close browser",
        description = "Close the browser session and free its slot. Its recording stays on \
                       the session (see get_session).",
        annotations(
            title = "Close browser",
            read_only_hint = false,
            destructive_hint = true,
            open_world_hint = false
        )
    )]
    async fn browser_close(
        &self,
        Parameters(args): Parameters<OptionalSessionArgs>,
    ) -> CallToolResult {
        finish(
            self.close_session(Kind::Browser, args.session_id.as_deref())
                .await,
        )
    }
}

impl HearthServer {
    async fn open_browser(&self, args: BrowserOpenArgs) -> FarmResult<Vec<ContentBlock>> {
        let caps = wd::browser_caps(args.engine, args.pool.as_deref());
        let id = wd::open(&self.farm, caps).await?;
        self.sessions.add(&id, Kind::Browser);
        if let Some(url) = args.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            let body = json!({"url": url});
            if let Err(e) = wd::command(&self.farm, &id, Method::POST, "/url", Some(body)).await {
                let _ = self.close_session(Kind::Browser, Some(&id)).await;
                return Err(e);
            }
        }
        let mut info = wd::page_summary(&self.farm, &id)
            .await
            .unwrap_or(Value::Null);
        if let Some(obj) = info.as_object_mut() {
            obj.insert("sessionId".into(), json!(id));
            obj.insert("engine".into(), json!(args.engine.browser_name()));
            obj.insert("liveView".into(), json!(self.live_view(&id)));
        }
        let png = wd::screenshot(&self.farm, &id, None).await?;
        Ok(vec![json_block(&info), image(png, "image/png")])
    }

    async fn type_into(&self, args: TypeArgs) -> FarmResult<Vec<ContentBlock>> {
        let id = self
            .sessions
            .resolve(Kind::Browser, args.session_id.as_deref())?;
        let el = wd::find_css(&self.farm, &id, &args.selector).await?;
        if args.clear {
            let path = format!("/element/{el}/clear");
            wd::command(&self.farm, &id, Method::POST, &path, None).await?;
        }
        let mut keys = args.text.clone();
        if args.press_enter {
            keys.push_str(ENTER);
        }
        let path = format!("/element/{el}/value");
        let body = json!({"text": keys});
        wd::command(&self.farm, &id, Method::POST, &path, Some(body)).await?;
        let done = if args.press_enter {
            " and pressed Enter"
        } else {
            ""
        };
        Ok(vec![text(format!(
            "Typed {} characters into {}{done}.",
            args.text.chars().count(),
            args.selector
        ))])
    }

    /// Ends a browser or device session this server may have opened.
    pub(crate) async fn close_session(
        &self,
        kind: Kind,
        given: Option<&str>,
    ) -> FarmResult<Vec<ContentBlock>> {
        let id = self.sessions.resolve(kind, given)?;
        let outcome = wd::close(&self.farm, &id).await;
        self.sessions.remove(&id);
        outcome?;
        Ok(vec![text(format!(
            "Closed session {id}. Its recording: {}",
            self.live_view(&id)
        ))])
    }

    /// The session's page in the farm's web UI.
    pub(crate) fn live_view(&self, id: &str) -> String {
        format!("{}/sessions/{id}", self.farm.base())
    }
}
