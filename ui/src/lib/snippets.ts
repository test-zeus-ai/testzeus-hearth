import type { Pool } from "./types";

export type Framework = "Playwright" | "CDP" | "Selenium" | "Appium";
export type Language = "JavaScript" | "Python" | "Java" | ".NET";

export interface Snippet {
  id: string;
  framework: Framework;
  language: Language;
  code: string;
}

export const KEY_PLACEHOLDER = "<YOUR_API_KEY>";

export interface Endpoint {
  /** e.g. https://farm.example.com */
  http: string;
  /** e.g. wss://farm.example.com */
  ws: string;
  host: string;
  secure: boolean;
}

export function endpointFrom(origin: string): Endpoint {
  const u = new URL(origin);
  const secure = u.protocol === "https:";
  return {
    http: `${u.protocol}//${u.host}`,
    ws: `${secure ? "wss" : "ws"}://${u.host}`,
    host: u.host,
    secure,
  };
}

const SELENIUM_BROWSER: Record<string, { js: string; py: string; java: string }> = {
  chromium: { js: "chrome", py: "ChromeOptions", java: "ChromeOptions" },
  firefox: { js: "firefox", py: "FirefoxOptions", java: "FirefoxOptions" },
};

const capitalise = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

function playwrightSnippets(pool: Pool, ep: Endpoint, key: string): Snippet[] {
  const engine = pool.engine ?? "chromium";
  const url = `${ep.ws}/playwright/${engine}?token=${key}`;
  const version = pool.playwrightVersion ? `Playwright ${pool.playwrightVersion}.x` : "the pool's Playwright version";
  const out: Snippet[] = [
    {
      id: `${pool.name}-pw-js`,
      framework: "Playwright",
      language: "JavaScript",
      code: `// Use ${version} on the client.
import { ${engine} } from "playwright";

const browser = await ${engine}.connect("${url}");
const page = await browser.newPage();`,
    },
    {
      id: `${pool.name}-pw-py`,
      framework: "Playwright",
      language: "Python",
      code: `# Use ${version} on the client.
from playwright.sync_api import sync_playwright

with sync_playwright() as p:
    browser = p.${engine}.connect("${url}")
    page = browser.new_page()`,
    },
    {
      id: `${pool.name}-pw-java`,
      framework: "Playwright",
      language: "Java",
      code: `// Use ${version} on the client.
try (Playwright playwright = Playwright.create()) {
  Browser browser = playwright.${engine}().connect("${url}");
  Page page = browser.newPage();
}`,
    },
    {
      id: `${pool.name}-pw-dotnet`,
      framework: "Playwright",
      language: ".NET",
      code: `// Use ${version} on the client.
using var playwright = await Playwright.CreateAsync();
var browser = await playwright.${capitalise(engine)}.ConnectAsync("${url}");
var page = await browser.NewPageAsync();`,
    },
  ];
  if (engine === "chromium") {
    out.push({
      id: `${pool.name}-cdp-js`,
      framework: "CDP",
      language: "JavaScript",
      code: `import { chromium } from "playwright";

const browser = await chromium.connectOverCDP("${ep.ws}/cdp/chromium?token=${key}");
const context = browser.contexts()[0] ?? (await browser.newContext());
const page = await context.newPage();`,
    });
  }
  return out;
}

function seleniumSnippets(pool: Pool, ep: Endpoint, key: string): Snippet[] {
  const b = SELENIUM_BROWSER[pool.engine ?? "chromium"] ?? SELENIUM_BROWSER.chromium!;
  const hub = `${ep.http}/wd/hub`;
  return [
    {
      id: `${pool.name}-se-js`,
      framework: "Selenium",
      language: "JavaScript",
      code: `import { Builder } from "selenium-webdriver";

// The API key is the basic-auth password; the user name is ignored.
const driver = await new Builder()
  .usingServer("${ep.secure ? "https" : "http"}://hearth:${key}@${ep.host}/wd/hub")
  .forBrowser("${b.js}")
  .build();`,
    },
    {
      id: `${pool.name}-se-py`,
      framework: "Selenium",
      language: "Python",
      code: `from selenium import webdriver
from selenium.webdriver.remote.client_config import ClientConfig

config = ClientConfig(remote_server_addr="${hub}", username="hearth", password="${key}")
driver = webdriver.Remote(command_executor="${hub}", options=webdriver.${b.py}(), client_config=config)`,
    },
    {
      id: `${pool.name}-se-java`,
      framework: "Selenium",
      language: "Java",
      code: `ClientConfig config = ClientConfig.defaultConfig()
    .baseUrl(new URL("${hub}"))
    .authenticateAs(new UsernameAndPassword("hearth", "${key}"));
WebDriver driver = RemoteWebDriver.builder()
    .oneOf(new ${b.java}())
    .config(config)
    .build();`,
    },
  ];
}

function appiumSnippets(pool: Pool, ep: Endpoint, key: string): Snippet[] {
  const ios = pool.platform === "ios";
  const platformName = ios ? "iOS" : "Android";
  const automation = ios ? "XCUITest" : "UiAutomator2";
  const app = "hearth:app:<sha256 from the Apps page>";
  const port = ep.host.includes(":") ? Number(ep.host.split(":")[1]) : ep.secure ? 443 : 80;
  const hostname = ep.host.split(":")[0];
  return [
    {
      id: `${pool.name}-ap-js`,
      framework: "Appium",
      language: "JavaScript",
      code: `import { remote } from "webdriverio";

const driver = await remote({
  protocol: "${ep.secure ? "https" : "http"}",
  hostname: "${hostname}",
  port: ${port},
  path: "/wd/hub",
  user: "hearth",
  key: "${key}",
  capabilities: {
    platformName: "${platformName}",
    "appium:automationName": "${automation}",
    "appium:app": "${app}",
    "hearth:options": { pool: "${pool.name}" },
  },
});`,
    },
    {
      id: `${pool.name}-ap-py`,
      framework: "Appium",
      language: "Python",
      code: `from appium import webdriver
from appium.options.common import AppiumOptions

options = AppiumOptions()
options.set_capability("platformName", "${platformName}")
options.set_capability("appium:automationName", "${automation}")
options.set_capability("appium:app", "${app}")
options.set_capability("hearth:options", {"pool": "${pool.name}"})

driver = webdriver.Remote("${ep.secure ? "https" : "http"}://hearth:${key}@${ep.host}/wd/hub", options=options)`,
    },
  ];
}

/** Every snippet that fits a pool, filled with the farm address and the key. */
export function snippetsForPool(pool: Pool, origin: string, key: string | null): Snippet[] {
  const ep = endpointFrom(origin);
  const k = key && key.length > 0 ? key : KEY_PLACEHOLDER;
  if (pool.kind === "device") return appiumSnippets(pool, ep, k);
  if (pool.protocol === "webdriver") return seleniumSnippets(pool, ep, k);
  return playwrightSnippets(pool, ep, k);
}

/** Replace every copy of the key in a snippet, e.g. to mask it for display. */
export function replaceKey(code: string, key: string, replacement: string): string {
  return key ? code.split(key).join(replacement) : code;
}
