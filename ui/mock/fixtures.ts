// Realistic data for the mock API. Times are relative to when the mock starts.
import type { App, Pool, Session } from "../src/lib/types";

export const MOCK_TEAM = "demo";
/** The key the mock accepts. Override with HEARTH_MOCK_KEY. */
export const MOCK_KEY = process.env.HEARTH_MOCK_KEY ?? "hk_demo_0123456789abcdef";

export function makePools(): Pool[] {
  return [
    { name: "chromium-1-65", kind: "browser", engine: "chromium", protocol: "playwright", playwrightVersion: "1.65", maxSessions: 40, ready: 4, leased: 3, queued: 0 },
    { name: "firefox-1-65", kind: "browser", engine: "firefox", protocol: "playwright", playwrightVersion: "1.65", maxSessions: 20, ready: 2, leased: 1, queued: 0 },
    { name: "webkit-1-65", kind: "browser", engine: "webkit", protocol: "playwright", playwrightVersion: "1.65", maxSessions: 10, ready: 0, leased: 10, queued: 3 },
    { name: "chromium-1-63", kind: "browser", engine: "chromium", protocol: "playwright", playwrightVersion: "1.63", maxSessions: 10, ready: 1, leased: 0, queued: 0 },
    { name: "chrome-webdriver", kind: "browser", engine: "chromium", protocol: "webdriver", maxSessions: 20, ready: 2, leased: 1, queued: 0 },
    { name: "firefox-webdriver", kind: "browser", engine: "firefox", protocol: "webdriver", maxSessions: 10, ready: 1, leased: 0, queued: 0 },
    { name: "pixel8-api35", kind: "device", platform: "android", protocol: "appium", deviceName: "Pixel 8", osVersion: "15", maxSessions: 6, ready: 1, leased: 2, queued: 1 },
    { name: "iphone-17-ios-27-2", kind: "device", platform: "ios", protocol: "appium", deviceName: "iPhone 17", osVersion: "27.2", maxSessions: 5, ready: 0, leased: 0, queued: 2, oldestWaitSecs: 95 },
    { name: "ipad-air-ios18", kind: "device", platform: "ios", protocol: "appium", deviceName: "iPad Air 11-inch", osVersion: "18.4", maxSessions: 4, ready: 2, leased: 1, queued: 0 },
  ];
}

const MIN = 60_000;

export function makeSessions(now = Date.now()): Session[] {
  const s = (
    id: string,
    pool: string,
    engine: Session["engine"],
    protocol: Session["protocol"],
    state: Session["state"],
    agoMin: number,
    lenMin: number | null,
    extra: Partial<Session> = {},
  ): Session => {
    const createdMs = now - agoMin * MIN - 4000;
    const startedMs = state === "queued" ? undefined : now - agoMin * MIN;
    const endedMs = lenMin === null || startedMs === undefined ? undefined : startedMs + lenMin * MIN;
    const done = state === "done" || state === "failed";
    return {
      id,
      team: MOCK_TEAM,
      pool,
      engine,
      protocol,
      state,
      pod: state === "queued" ? undefined : `${pool}-${id.slice(-5)}`,
      createdMs,
      startedMs,
      endedMs,
      artifacts: done ? ["video.mp4", "trace.zip", "network.har", "logs/browser.log"] : [],
      artifactPrefix: done ? `${MOCK_TEAM}/2026-11-30/${id}/` : undefined,
      ...extra,
    };
  };

  return [
    s("s_7Kq2fA91bX", "chromium-1-65", "chromium", "playwright", "running", 2.3, null, { client: "Playwright/1.65.1 (checkout.spec.ts)", name: "checkout applies a coupon" }),
    s("s_3Rt8mZ02cY", "firefox-1-65", "firefox", "playwright", "running", 0.6, null, { client: "Playwright/1.65.1 (python)" }),
    s("s_9Pd4nW55eQ", "pixel8-api35", "android", "appium", "running", 7.1, null, { client: "WebdriverIO/9.4.1" }),
    s("s_1Vb6hJ33kL", "ipad-air-ios18", "ios", "appium", "running", 4.4, null, { client: "Appium-Python-Client/5.1" }),
    s("s_5Gc0xT77pR", "chrome-webdriver", "chromium", "webdriver", "running", 1.2, null, { client: "selenium/4.38.0 (java)" }),
    s("s_2Hn5yU18qM", "webkit-1-65", "webkit", "playwright", "queued", 0.2, null, { client: "Playwright/1.65.1 (cart.spec.ts)" }),
    s("s_6Lm3kE29wN", "webkit-1-65", "webkit", "playwright", "queued", 0.1, null, { client: "Playwright/1.65.1" }),
    s("s_8Zx1cV40bA", "chromium-1-65", "chromium", "cdp", "finishing", 3.5, 3.4, { client: "Playwright/1.65.1 (connectOverCDP)" }),
    s("s_4Qw7eR62tY", "chromium-1-65", "chromium", "playwright", "done", 12, 3.2, { client: "Playwright/1.65.1 (search.spec.ts)" }),
    s("s_0As9dF84gH", "firefox-1-65", "firefox", "playwright", "done", 26, 1.1, { client: "Playwright/1.65.1" }),
    s("s_Jk2lZ06xC1", "pixel8-api35", "android", "appium", "failed", 41, 0.4, {
      client: "WebdriverIO/9.4.1",
      error: "App hearth:app:4be1…9c0d failed to install: INSTALL_FAILED_NO_MATCHING_ABIS",
      artifacts: ["logs/appium.log", "logs/logcat.txt"],
    }),
    s("s_Vb3nM28qW4", "webkit-1-65", "webkit", "playwright", "failed", 58, 0.05, {
      client: "Playwright/1.62.0",
      error: "Browser closed unexpectedly: the page crashed (out of memory)",
      artifacts: ["video.mp4", "logs/browser.log"],
    }),
    s("s_Ty5uI47oP9", "ipad-air-ios18", "ios", "appium", "done", 95, 12.7, { client: "Appium-Python-Client/5.1" }),
    s("s_Er6tY39uI2", "chromium-1-63", "chromium", "playwright", "done", 180, 0.8, { client: "Playwright/1.63.2" }),
    s("s_Qa1zX50sW3", "firefox-webdriver", "firefox", "webdriver", "done", 1500, 4.6, { client: "selenium/4.38.0 (python)" }),
  ];
}

export function makeApps(now = Date.now()): App[] {
  const app = (name: string, sha256: string, size: number, agoMin: number): App => ({
    name,
    sha256,
    size,
    uploadedMs: now - agoMin * MIN,
    ref: `hearth:app:${sha256}`,
  });
  return [
    app("shop-release-4.12.0.apk", "4be1c7f2a9d03e5b6a71c88f0e2d4b91a6c3f5e7d9b0a2c4e6f8a1b3c5d79c0d", 48_213_504, 45),
    app("Shop.app.zip", "a0f3e9d1c2b4a6987e5d3c1b0a9f8e7d6c5b4a3928170615f4e3d2c1b0a9f8e7", 61_440_000, 60 * 26),
  ];
}
