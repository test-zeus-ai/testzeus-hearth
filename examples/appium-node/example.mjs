// Appium on a Hearth farm with WebdriverIO. `node example.mjs [android|ios]`.
// Needs HEARTH_APP: the hearth:app:<sha256> reference of an uploaded app.
import { remote } from "webdriverio";

const platform = process.argv[2] ?? "android";
const farm = new URL(process.env.HEARTH_URL ?? "http://localhost:8080");
const key = process.env.HEARTH_KEY;
const app = process.env.HEARTH_APP;
if (!key) throw new Error("set HEARTH_KEY to a team's API key (`hearth key`)");
if (!app?.startsWith("hearth:app:")) throw new Error("set HEARTH_APP to a hearth:app:<sha256> reference");

const capabilities =
  platform === "ios"
    ? { platformName: "iOS", "appium:automationName": "XCUITest" }
    : { platformName: "Android", "appium:automationName": "UiAutomator2" };
capabilities["appium:app"] = app;
if (process.env.HEARTH_POOL) capabilities["hearth:options"] = { pool: process.env.HEARTH_POOL };

const secure = farm.protocol === "https:";
const driver = await remote({
  protocol: secure ? "https" : "http",
  hostname: farm.hostname,
  port: Number(farm.port || (secure ? 443 : 80)),
  path: "/wd/hub",
  headers: { Authorization: `Bearer ${key}` },
  // Long enough to wait in the farm's queue for a free device.
  connectionRetryTimeout: 600_000,
  logLevel: "warn",
  capabilities,
});
try {
  const { width, height } = await driver.getWindowSize();
  console.log(`${platform}: session ${driver.sessionId}, window ${width}x${height}`);
} finally {
  await driver.deleteSession();
}
