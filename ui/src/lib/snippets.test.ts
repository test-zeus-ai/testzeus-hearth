import { describe, expect, it } from "vitest";
import { endpointFrom, KEY_PLACEHOLDER, replaceKey, snippetsForPool } from "./snippets";
import type { Pool } from "./types";

const chromium: Pool = { name: "chromium-1-64", kind: "browser", engine: "chromium", protocol: "playwright", playwrightVersion: "1.64", maxSessions: 1, ready: 0, leased: 0, queued: 0 };
const firefoxWd: Pool = { ...chromium, name: "ff-wd", engine: "firefox", protocol: "webdriver", playwrightVersion: undefined };
const pixel: Pool = { name: "pixel8", kind: "device", platform: "android", protocol: "appium", maxSessions: 1, ready: 0, leased: 0, queued: 0 };
const ipad: Pool = { ...pixel, name: "ipad", platform: "ios" };

describe("endpointFrom", () => {
  it("derives ws and http bases", () => {
    expect(endpointFrom("https://farm.example.com")).toMatchObject({ ws: "wss://farm.example.com", secure: true });
    expect(endpointFrom("http://localhost:8080")).toMatchObject({ ws: "ws://localhost:8080", host: "localhost:8080", secure: false });
  });
});

describe("snippetsForPool", () => {
  it("gives Playwright in four languages plus CDP for Chromium", () => {
    const s = snippetsForPool(chromium, "https://farm.example.com", "KEY1");
    expect(s.map((x) => `${x.framework}/${x.language}`)).toEqual([
      "Playwright/JavaScript",
      "Playwright/Python",
      "Playwright/Java",
      "Playwright/.NET",
      "CDP/JavaScript",
    ]);
    for (const x of s) expect(x.code).toContain("KEY1");
    expect(s[0]!.code).toContain('chromium.connect("wss://farm.example.com/playwright/chromium?token=KEY1")');
    expect(s[0]!.code).toContain("1.64.x");
    expect(s[3]!.code).toContain("playwright.Chromium.ConnectAsync");
  });

  it("gives Selenium for webdriver pools, with the right browser", () => {
    const s = snippetsForPool(firefoxWd, "http://localhost:8080", "KEY2");
    expect(s.map((x) => x.language)).toEqual(["JavaScript", "Python", "Java"]);
    expect(s.every((x) => x.framework === "Selenium")).toBe(true);
    expect(s[0]!.code).toContain('forBrowser("firefox")');
    expect(s[0]!.code).toContain("http://hearth:KEY2@localhost:8080/wd/hub");
    expect(s[2]!.code).toContain("new FirefoxOptions()");
  });

  it("gives Appium for devices with the platform's driver", () => {
    const android = snippetsForPool(pixel, "https://farm.example.com", "K");
    expect(android.map((x) => x.language)).toEqual(["JavaScript", "Python"]);
    expect(android[0]!.code).toContain('"UiAutomator2"');
    expect(android[0]!.code).toContain("port: 443");
    expect(android[0]!.code).toContain('pool: "pixel8"');
    expect(snippetsForPool(ipad, "https://farm.example.com", "K")[1]!.code).toContain('"XCUITest"');
  });

  it("uses a placeholder without a key", () => {
    const s = snippetsForPool(chromium, "https://farm.example.com", null);
    expect(s[0]!.code).toContain(KEY_PLACEHOLDER);
  });
});

describe("replaceKey", () => {
  it("replaces every copy", () => {
    expect(replaceKey("a KEY b KEY", "KEY", "***")).toBe("a *** b ***");
    expect(replaceKey("abc", "", "x")).toBe("abc");
  });
});
