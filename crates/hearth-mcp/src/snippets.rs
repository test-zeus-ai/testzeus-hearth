//! How a test suite connects to the farm: endpoints and a short snippet per framework and
//! language. The key is always read from `HEARTH_KEY`; the real key is never printed.

use crate::client::{FarmError, FarmResult};
use crate::params::{ConnectionArgs, Framework, Language};

/// The farm URL with `ws` for `http` (and `wss` for `https`).
pub fn ws_url(base: &str) -> String {
    match base.strip_prefix("http") {
        Some(rest) => format!("ws{rest}"),
        None => base.to_owned(),
    }
}

/// The whole answer of `connection_info`.
pub fn connection_info(
    base: &str,
    args: &ConnectionArgs,
    playwright_versions: &[String],
) -> FarmResult<String> {
    let language = args.language.unwrap_or(match args.framework {
        Framework::Appium => Language::Python,
        _ => Language::Js,
    });
    let engine = engine(args.framework, args.engine.as_deref())?;
    let snippet = snippet(args.framework, language, &engine)?;
    let ws = ws_url(base);
    let mut out = format!(
        "Endpoints\n\
         - Playwright: {ws}/playwright/{{chromium|firefox|webkit}}\n\
         - CDP (Chromium): {ws}/cdp/chromium\n\
         - WebDriver (Selenium, Appium): {base}/wd/hub\n\
         - Web UI (live view, recordings): {base}\n\n\
         Auth: `Authorization: Bearer $HEARTH_KEY`, or the key as the basic-auth password for \
         WebDriver clients. Keep the key in the HEARTH_KEY environment variable; never commit it.\n\n\
         Environment:\n  export HEARTH_URL={base}\n  export HEARTH_KEY=...   # your API key\n"
    );
    if args.framework == Framework::Playwright && !playwright_versions.is_empty() {
        out.push_str(&format!(
            "\nThe client's Playwright major.minor must match a pool: this farm runs {}.\n",
            playwright_versions.join(", ")
        ));
    }
    out.push_str("\n```");
    out.push_str(snippet.trim_start());
    out.push_str("```\n");
    Ok(out
        .replace("{ENGINE_TYPE}", &capitalized(&engine))
        .replace("{ENGINE}", &engine))
}

/// `chromium` becomes `Chromium`, for class and property names in snippets.
fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The engine to show, checked against the framework.
fn engine(framework: Framework, given: Option<&str>) -> FarmResult<String> {
    let (allowed, default): (&[&str], &str) = match framework {
        Framework::Playwright => (&["chromium", "firefox", "webkit"], "chromium"),
        Framework::Selenium => (&["chrome", "firefox"], "chrome"),
        Framework::Appium => (&["android", "ios"], "android"),
    };
    let engine = given.map(str::trim).map(str::to_lowercase);
    match engine.as_deref() {
        None | Some("") => Ok(default.to_owned()),
        Some(e) if allowed.contains(&e) => Ok(e.to_owned()),
        Some(e) => Err(FarmError::Invalid(format!(
            "{e:?} is not an engine for this framework; use one of {}",
            allowed.join(", ")
        ))),
    }
}

fn snippet(framework: Framework, language: Language, engine: &str) -> FarmResult<&'static str> {
    use Framework::*;
    use Language::*;
    Ok(match (framework, language) {
        (Playwright, Js) => PW_JS,
        (Playwright, Python) => PW_PY,
        (Playwright, Java) => PW_JAVA,
        (Playwright, Dotnet) => PW_DOTNET,
        (Selenium, Js) => SE_JS,
        (Selenium, Python) => SE_PY,
        (Selenium, Java) => SE_JAVA,
        (Appium, Python) if engine == "ios" => APPIUM_PY_IOS,
        (Appium, Python) => APPIUM_PY_ANDROID,
        (Appium, Js) if engine == "ios" => APPIUM_JS_IOS,
        (Appium, Js) => APPIUM_JS_ANDROID,
        _ => {
            return Err(FarmError::Invalid(
                "no snippet for that pair; Playwright: js, python, java, dotnet. \
                 Selenium: js, python, java. Appium: python, js"
                    .into(),
            ));
        }
    })
}

const PW_JS: &str = r#"js
// npm install playwright@<the farm's version>
import { {ENGINE} } from "playwright";

const ws = process.env.HEARTH_URL.replace(/^http/, "ws");
const browser = await {ENGINE}.connect(`${ws}/playwright/{ENGINE}`, {
  headers: { Authorization: `Bearer ${process.env.HEARTH_KEY}` },
});
const page = await browser.newPage();
await page.goto("https://example.com");
await browser.close();

// Playwright Test: in playwright.config.ts
// use: { connectOptions: { wsEndpoint: `${ws}/playwright/{ENGINE}`,
//        headers: { Authorization: `Bearer ${process.env.HEARTH_KEY}` } } }
"#;

const PW_PY: &str = r#"python
import os
from playwright.sync_api import sync_playwright

ws = os.environ["HEARTH_URL"].replace("http", "ws", 1)
with sync_playwright() as p:
    browser = p.{ENGINE}.connect(
        f"{ws}/playwright/{ENGINE}",
        headers={"Authorization": f"Bearer {os.environ['HEARTH_KEY']}"},
    )
    page = browser.new_page()
    page.goto("https://example.com")
    browser.close()
"#;

const PW_JAVA: &str = r#"java
String ws = System.getenv("HEARTH_URL").replaceFirst("^http", "ws");
String key = System.getenv("HEARTH_KEY");
try (Playwright playwright = Playwright.create()) {
  Browser browser = playwright.{ENGINE}().connect(
      ws + "/playwright/{ENGINE}",
      new BrowserType.ConnectOptions().setHeaders(Map.of("Authorization", "Bearer " + key)));
  Page page = browser.newPage();
  page.navigate("https://example.com");
}
"#;

const PW_DOTNET: &str = r#"csharp
var ws = Regex.Replace(Environment.GetEnvironmentVariable("HEARTH_URL")!, "^http", "ws");
var key = Environment.GetEnvironmentVariable("HEARTH_KEY");
using var playwright = await Playwright.CreateAsync();
await using var browser = await playwright.{ENGINE_TYPE}.ConnectAsync(
    $"{ws}/playwright/{ENGINE}",
    new BrowserTypeConnectOptions { Headers = new Dictionary<string, string> { ["Authorization"] = $"Bearer {key}" } });
var page = await browser.NewPageAsync();
await page.GotoAsync("https://example.com");
"#;

const SE_JS: &str = r#"js
import { Builder } from "selenium-webdriver";

const host = process.env.HEARTH_URL.replace("://", `://hearth:${process.env.HEARTH_KEY}@`);
const driver = await new Builder().usingServer(`${host}/wd/hub`).forBrowser("{ENGINE}").build();
try {
  await driver.get("https://example.com");
} finally {
  await driver.quit();
}
"#;

const SE_PY: &str = r#"python
import os
from selenium import webdriver
from selenium.webdriver.remote.client_config import ClientConfig

hub = os.environ["HEARTH_URL"] + "/wd/hub"
config = ClientConfig(remote_server_addr=hub, username="hearth", password=os.environ["HEARTH_KEY"])
driver = webdriver.Remote(command_executor=hub, options=webdriver.{ENGINE_TYPE}Options(), client_config=config)
driver.get("https://example.com")
driver.quit()
"#;

const SE_JAVA: &str = r#"java
ClientConfig config = ClientConfig.defaultConfig()
    .baseUrl(new URL(System.getenv("HEARTH_URL") + "/wd/hub"))
    .authenticateAs(new UsernameAndPassword("hearth", System.getenv("HEARTH_KEY")));
WebDriver driver = RemoteWebDriver.builder().oneOf(new {ENGINE_TYPE}Options()).config(config).build();
driver.get("https://example.com");
driver.quit();
"#;

const APPIUM_PY_ANDROID: &str = r#"python
import os
from appium import webdriver
from appium.options.common import AppiumOptions
from appium.webdriver.client_config import AppiumClientConfig

hub = os.environ["HEARTH_URL"] + "/wd/hub"
options = AppiumOptions()
options.set_capability("platformName", "Android")
options.set_capability("appium:automationName", "UiAutomator2")
options.set_capability("appium:app", "hearth:app:<sha256>")  # from upload_app
config = AppiumClientConfig(remote_server_addr=hub, username="hearth", password=os.environ["HEARTH_KEY"])
driver = webdriver.Remote(hub, options=options, client_config=config)
"#;

const APPIUM_PY_IOS: &str = r#"python
import os
from appium import webdriver
from appium.options.common import AppiumOptions
from appium.webdriver.client_config import AppiumClientConfig

hub = os.environ["HEARTH_URL"] + "/wd/hub"
options = AppiumOptions()
options.set_capability("platformName", "iOS")
options.set_capability("appium:automationName", "XCUITest")
options.set_capability("appium:app", "hearth:app:<sha256>")  # from upload_app
config = AppiumClientConfig(remote_server_addr=hub, username="hearth", password=os.environ["HEARTH_KEY"])
driver = webdriver.Remote(hub, options=options, client_config=config)
"#;

const APPIUM_JS_ANDROID: &str = r#"js
import { remote } from "webdriverio";

const url = new URL(process.env.HEARTH_URL);
const driver = await remote({
  protocol: url.protocol.replace(":", ""), hostname: url.hostname,
  port: Number(url.port || (url.protocol === "https:" ? 443 : 80)), path: "/wd/hub",
  headers: { Authorization: `Bearer ${process.env.HEARTH_KEY}` },
  capabilities: {
    platformName: "Android",
    "appium:automationName": "UiAutomator2",
    "appium:app": "hearth:app:<sha256>", // from upload_app
  },
});
"#;

const APPIUM_JS_IOS: &str = r#"js
import { remote } from "webdriverio";

const url = new URL(process.env.HEARTH_URL);
const driver = await remote({
  protocol: url.protocol.replace(":", ""), hostname: url.hostname,
  port: Number(url.port || (url.protocol === "https:" ? 443 : 80)), path: "/wd/hub",
  headers: { Authorization: `Bearer ${process.env.HEARTH_KEY}` },
  capabilities: {
    platformName: "iOS",
    "appium:automationName": "XCUITest",
    "appium:app": "hearth:app:<sha256>", // from upload_app
  },
});
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn args(
        framework: Framework,
        language: Option<Language>,
        engine: Option<&str>,
    ) -> ConnectionArgs {
        ConnectionArgs {
            framework,
            language,
            engine: engine.map(str::to_owned),
        }
    }

    #[test]
    fn ws_url_keeps_tls() {
        assert_eq!(ws_url("https://farm.test"), "wss://farm.test");
        assert_eq!(ws_url("http://localhost:8080"), "ws://localhost:8080");
    }

    #[test]
    fn playwright_python_uses_the_engine_and_env_key() {
        let a = args(
            Framework::Playwright,
            Some(Language::Python),
            Some("firefox"),
        );
        let out = connection_info("http://farm.test", &a, &["1.64".into()]).expect("info");
        assert!(out.contains("p.firefox.connect"));
        assert!(out.contains("/playwright/firefox"));
        assert!(out.contains("os.environ['HEARTH_KEY']"));
        assert!(out.contains("this farm runs 1.64"));
        assert!(out.contains("export HEARTH_URL=http://farm.test"));
    }

    #[test]
    fn every_supported_pair_has_a_snippet() {
        use Framework::*;
        use Language::*;
        for (f, l) in [
            (Playwright, Js),
            (Playwright, Python),
            (Playwright, Java),
            (Playwright, Dotnet),
            (Selenium, Js),
            (Selenium, Python),
            (Selenium, Java),
            (Appium, Python),
            (Appium, Js),
        ] {
            let out = connection_info("http://f", &args(f, Some(l), None), &[]).expect("snippet");
            assert!(out.contains("HEARTH_KEY"), "{f:?} {l:?}");
            assert!(!out.contains("{ENGINE"), "{f:?} {l:?}");
        }
    }

    #[test]
    fn class_names_follow_the_engine() {
        let a = args(Framework::Selenium, Some(Language::Python), Some("firefox"));
        let out = connection_info("http://f", &a, &[]).expect("info");
        assert!(out.contains("webdriver.FirefoxOptions()"));
        let a = args(
            Framework::Playwright,
            Some(Language::Dotnet),
            Some("webkit"),
        );
        let out = connection_info("http://f", &a, &[]).expect("info");
        assert!(out.contains("playwright.Webkit.ConnectAsync"));
    }

    #[test]
    fn refuses_mismatched_engines_and_pairs() {
        let a = args(Framework::Selenium, None, Some("webkit"));
        assert!(connection_info("http://f", &a, &[]).is_err());
        let a = args(Framework::Appium, Some(Language::Dotnet), None);
        assert!(connection_info("http://f", &a, &[]).is_err());
    }

    #[test]
    fn appium_defaults_to_python_android() {
        let out =
            connection_info("http://f", &args(Framework::Appium, None, None), &[]).expect("info");
        assert!(out.contains("UiAutomator2") && out.contains("AppiumOptions"));
    }
}
