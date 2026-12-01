// Appium sessions on real devices: an Android emulator and iOS simulators served by a
// hearth-agent. Run with ./run-devices.sh (it starts the agent). Skipped without devices.
import assert from "node:assert/strict";
import { readFileSync, existsSync } from "node:fs";
import { test } from "node:test";
import { remote } from "webdriverio";
import WebSocket from "ws";
import { api, eventually, finished, http, key } from "./farm.mjs";

const url = new URL(http);
const pools = await api("/api/pools");
const ready = (name) => pools.some((p) => p.name === name && p.kind === "device" && p.ready + p.leased > 0);
const fixture = (f) => new URL(`../fixtures/out/${f}`, import.meta.url);

async function upload(file, name) {
  if (!existsSync(fixture(file))) return null;
  return api("/api/apps", { method: "POST", body: readFileSync(fixture(file)), headers: { "x-filename": name } });
}

function connect(capabilities) {
  return remote({
    protocol: url.protocol.replace(":", ""),
    hostname: url.hostname,
    port: Number(url.port || 80),
    path: "/wd/hub",
    user: "team",
    key,
    logLevel: "warn",
    connectionRetryTimeout: 900_000,
    connectionRetryCount: 0,
    capabilities,
  });
}

async function controlHello(id) {
  const sock = new WebSocket(`${http.replace(/^http/, "ws")}/api/sessions/${id}/control`, { headers: { authorization: `Bearer ${key}` } });
  const hello = await new Promise((resolve, reject) => {
    sock.once("message", (m) => resolve(JSON.parse(m.toString())));
    sock.once("error", reject);
  });
  openSockets.add(sock);
  sock.once("close", () => openSockets.delete(sock));
  return { sock, hello };
}

// A failed check must not leave a control socket open: it keeps the test runner alive.
const openSockets = new Set();
function closeSockets() {
  for (const s of openSockets) s.terminate();
  openSockets.clear();
}

async function liveFrame(id) {
  const res = await fetch(`${http}/api/sessions/${id}/live?frame=1`, { headers: { authorization: `Bearer ${key}` } });
  assert.equal(res.status, 200);
  const buf = Buffer.from(await res.arrayBuffer());
  assert.ok(buf[0] === 0xff && buf[1] === 0xd8, "not a JPEG");
}

for (const pool of ["iphone17-ios27", "ipadair11-ios27"]) {
  test(`iOS ${pool}: install, tap, live view, take control, video`, { skip: !ready(pool) && `no ${pool} devices` }, async () => {
    const app = await upload("HearthDemo.app.zip", "HearthDemo.app.zip");
    assert.ok(app, "run fixtures/build-apps.sh first");
    const driver = await connect({ platformName: "iOS", "appium:app": app.ref, "hearth:options": { pool } });
    let id;
    try {
      id = driver.sessionId;
      const button = await driver.$("~tap");
      await button.click();
      await button.click();
      assert.equal(await (await driver.$("~status")).getText(), "Tapped 2");
      await liveFrame(id);
      const { sock, hello } = await controlHello(id);
      assert.equal(hello.kind, "device");
      if (pool.startsWith("ipad")) assert.ok(hello.width > hello.height, `iPad not in landscape: ${hello.width}x${hello.height}`);
      const r = await button.getLocation();
      const size = await button.getSize();
      sock.send(JSON.stringify({ type: "tap", x: (r.x + size.width / 2) / hello.width, y: (r.y + size.height / 2) / hello.height }));
      await eventually(async () => (await (await driver.$("~status")).getText()) === "Tapped 3", { timeout: 30_000, what: "the tap from take control" });
      sock.close();
    } finally {
      closeSockets();
      await driver.deleteSession();
    }
    const done = await finished(id);
    assert.equal(done.state, "done", done.error);
    await eventually(async () => (await api(`/api/sessions/${id}`)).artifacts.includes("video.mp4"), { timeout: 180_000, what: "the device video" });
  });
}

test("Android: install, run, live view, video", { skip: !ready("pixel-api35") && "no Android devices" }, async () => {
  const app = await upload("demo.apk", "demo.apk");
  assert.ok(app, "run fixtures/build-apps.sh first");
  const driver = await connect({
    platformName: "Android",
    "appium:app": app.ref,
    "appium:autoGrantPermissions": true,
    "hearth:options": { pool: "pixel-api35" },
  });
  let id;
  try {
    id = driver.sessionId;
    // The uploaded app was installed by the farm (this sample app exits right after it starts).
    assert.equal(await driver.isAppInstalled("io.appium.settings"), true);
    await driver.activateApp("com.android.settings");
    await eventually(async () => (await driver.getCurrentPackage()) === "com.android.settings", { timeout: 30_000, what: "Settings in front" });
    const png = await driver.takeScreenshot();
    assert.ok(png.length > 1000);
    await liveFrame(id);
    const { sock, hello } = await controlHello(id);
    assert.equal(hello.kind, "device");
    sock.send(JSON.stringify({ type: "button", name: "home" }));
    await eventually(async () => (await driver.getCurrentPackage()) !== "com.android.settings", { timeout: 30_000, what: "home from take control" });
    sock.close();
  } finally {
    closeSockets();
    await driver.deleteSession();
  }
  const done = await finished(id);
  assert.equal(done.state, "done", done.error);
  await eventually(async () => (await api(`/api/sessions/${id}`)).artifacts.includes("video.mp4"), { timeout: 180_000, what: "the device video" });
});

test("devices refuse host-reaching capabilities and commands", { skip: !ready("pixel-api35") && "no Android devices" }, async () => {
  const bad = await api("/wd/hub/session", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ capabilities: { alwaysMatch: { platformName: "Android", "appium:app": "http://169.254.169.254/x.apk" } } }),
    expect: 400,
  });
  assert.match(bad.value.message, /upload the app first/);
  const driver = await connect({ platformName: "Android", "appium:chromedriverExecutable": "/bin/sh", "hearth:options": { pool: "pixel-api35" } });
  try {
    await assert.rejects(driver.execute("mobile: shell", { command: "id" }), /not allowed/);
    await assert.rejects(driver.execute("mobile: installApp", { appPath: "http://example.com/x.apk" }), /not allowed/);
  } finally {
    closeSockets();
    await driver.deleteSession();
  }
});

test("an idle device session is ended and the device comes back", { skip: (!ready("pixel-api35") || process.env.HEARTH_SKIP_SLOW) && "slow; needs Android devices" }, async () => {
  const driver = await connect({ platformName: "Android", "hearth:options": { pool: "pixel-api35" } });
  const id = driver.sessionId;
  const s = await finished(id, 240_000);
  assert.equal(s.state, "failed");
  assert.match(s.error, /no command for too long/);
  await eventually(async () => (await api("/api/pools")).find((p) => p.name === "pixel-api35")?.ready >= 1, { timeout: 240_000, what: "the emulator to be ready again" });
});
