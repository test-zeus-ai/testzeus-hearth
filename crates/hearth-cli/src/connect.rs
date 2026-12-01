//! `hearth connect`: copy-paste snippets that point a test suite at the farm. The key is always
//! read from `$HEARTH_KEY`, never printed.

use anyhow::{Result, bail};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Framework {
    Playwright,
    Cdp,
    Selenium,
    Appium,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Lang {
    Js,
    Python,
    Java,
    Dotnet,
}

/// A snippet for one framework and language, or an explanation of what exists.
pub fn snippet(url: &str, fw: Framework, lang: Lang, engine: &str) -> Result<String> {
    let ws = url.trim_end_matches('/').replacen("http", "ws", 1);
    let http = url.trim_end_matches('/');
    let hub_host = http.split("://").nth(1).unwrap_or(http);
    let scheme = http.split("://").next().unwrap_or("http");
    let s = match (fw, lang) {
        (Framework::Playwright, Lang::Js) => format!(
            "// npm i -D playwright@1.65   (match the farm's Playwright version)\nimport {{ {engine} }} from \"playwright\";\nconst browser = await {engine}.connect(`{ws}/playwright/{engine}?token=${{process.env.HEARTH_KEY}}`);\nconst page = await browser.newPage();"
        ),
        (Framework::Playwright, Lang::Python) => format!(
            "# pip install playwright==1.65.*\nimport os\nfrom playwright.sync_api import sync_playwright\nwith sync_playwright() as p:\n    browser = p.{engine}.connect(f\"{ws}/playwright/{engine}?token={{os.environ['HEARTH_KEY']}}\")\n    page = browser.new_page()"
        ),
        (Framework::Playwright, Lang::Java) => format!(
            "// com.microsoft.playwright:playwright:1.65.x\nBrowser browser = Playwright.create().{engine}()\n    .connect(\"{ws}/playwright/{engine}?token=\" + System.getenv(\"HEARTH_KEY\"));"
        ),
        (Framework::Playwright, Lang::Dotnet) => {
            let pascal = format!("{}{}", engine[..1].to_uppercase(), &engine[1..]);
            format!(
                "// Microsoft.Playwright 1.65.x\nvar pw = await Playwright.CreateAsync();\nvar browser = await pw.{pascal}.ConnectAsync($\"{ws}/playwright/{engine}?token={{Environment.GetEnvironmentVariable(\"HEARTH_KEY\")}}\");"
            )
        }
        (Framework::Cdp, Lang::Js) => format!(
            "import {{ chromium }} from \"playwright\";\nconst browser = await chromium.connectOverCDP(`{ws}/cdp/chromium?token=${{process.env.HEARTH_KEY}}`);\n// puppeteer: puppeteer.connect({{ browserWSEndpoint: `{ws}/cdp/chromium?token=${{process.env.HEARTH_KEY}}` }})"
        ),
        (Framework::Selenium, Lang::Js) => format!(
            "import {{ Builder }} from \"selenium-webdriver\";\nconst driver = await new Builder()\n  .usingServer(`{scheme}://hearth:${{process.env.HEARTH_KEY}}@{hub_host}/wd/hub`)\n  .forBrowser(\"chrome\") // or \"firefox\"\n  .build();"
        ),
        (Framework::Selenium, Lang::Python) => format!(
            "import os\nfrom selenium import webdriver\nfrom selenium.webdriver.remote.client_config import ClientConfig\nconfig = ClientConfig(remote_server_addr=\"{http}/wd/hub\", username=\"hearth\", password=os.environ[\"HEARTH_KEY\"])\ndriver = webdriver.Remote(\"{http}/wd/hub\", options=webdriver.ChromeOptions(), client_config=config)"
        ),
        (Framework::Selenium, Lang::Java) => format!(
            "ClientConfig config = ClientConfig.defaultConfig().baseUri(URI.create(\"{http}/wd/hub\"))\n    .authenticateAs(new UsernameAndPassword(\"hearth\", System.getenv(\"HEARTH_KEY\")));\nWebDriver driver = RemoteWebDriver.builder().oneOf(new ChromeOptions()).config(config).build();"
        ),
        (Framework::Appium, Lang::Python) => format!(
            "# hearth app upload app.apk   -> prints hearth:app:<sha256>\nimport os\nfrom appium import webdriver\nfrom appium.options.android import UiAutomator2Options\nfrom selenium.webdriver.remote.client_config import ClientConfig\nopts = UiAutomator2Options().load_capabilities({{\"platformName\": \"Android\", \"appium:app\": \"hearth:app:<sha256>\"}})\nconfig = ClientConfig(remote_server_addr=\"{http}/wd/hub\", username=\"hearth\", password=os.environ[\"HEARTH_KEY\"])\ndriver = webdriver.Remote(\"{http}/wd/hub\", options=opts, client_config=config)"
        ),
        (Framework::Appium, Lang::Js) => format!(
            "// hearth app upload app.apk   -> prints hearth:app:<sha256>\nimport {{ remote }} from \"webdriverio\";\nconst driver = await remote({{\n  protocol: \"{scheme}\", hostname: \"{host}\", path: \"/wd/hub\",\n  user: \"hearth\", key: process.env.HEARTH_KEY,\n  capabilities: {{ platformName: \"Android\", \"appium:app\": \"hearth:app:<sha256>\" }},\n}});",
            host = hub_host
        ),
        (fw, lang) => bail!("no {lang:?} snippet for {fw:?}; try --lang js or --lang python"),
    };
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_use_the_farm_url_and_never_a_key() {
        let s = snippet(
            "https://farm.example.com",
            Framework::Playwright,
            Lang::Js,
            "firefox",
        )
        .unwrap();
        assert!(
            s.contains("wss://farm.example.com/playwright/firefox?token=${process.env.HEARTH_KEY}")
        );
        let s = snippet(
            "http://localhost:8080",
            Framework::Selenium,
            Lang::Js,
            "chromium",
        )
        .unwrap();
        assert!(s.contains("http://hearth:${process.env.HEARTH_KEY}@localhost:8080/wd/hub"));
        let s = snippet("http://h", Framework::Playwright, Lang::Dotnet, "webkit").unwrap();
        assert!(s.contains("pw.Webkit.ConnectAsync"));
        assert!(snippet("http://h", Framework::Appium, Lang::Dotnet, "x").is_err());
    }
}
