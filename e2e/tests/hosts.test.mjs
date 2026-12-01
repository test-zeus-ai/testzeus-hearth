// Adding a Mac from the farm, the way a QA engineer does it: create the host, paste the join
// line on the Mac, choose its simulators, run a test on one, drain it, shrink it, remove it.
// Needs macOS with Xcode, an iOS runtime and Appium with the XCUITest driver, and the
// hearth-agent binary on PATH. Run with ./run-hosts.sh.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { remote } from "webdriverio";
import { api, eventually, finished, http, key } from "./farm.mjs";

const NAME = process.env.HEARTH_E2E_HOST ?? "e2e-mac";
const DEVICE_TYPE = process.env.HEARTH_E2E_DEVICE_TYPE ?? "iPhone 17";
const PORT = Number(process.env.HEARTH_E2E_AGENT_PORT ?? 4810);
const mac = process.platform === "darwin" && process.env.HEARTH_E2E_HOSTS === "1";
const config = mkdtempSync(join(tmpdir(), "hearth-hosts-"));
let agent;

const host = () => api(`/api/hosts/${NAME}`);
const pools = () => api("/api/pools");

after(async () => {
  agent?.kill("SIGTERM");
  await api(`/api/hosts/${NAME}`, { method: "DELETE", expect: 200 }).catch(() => {});
});

test("admins manage hosts; the API explains bad names", async () => {
  const me = await api("/api/me");
  assert.equal(me.admin, true, "the default team is an admin team");
  if (process.env.HEARTH_LIMITED_KEY) {
    const denied = await api("/api/hosts", { auth: process.env.HEARTH_LIMITED_KEY, expect: 403 });
    assert.equal(denied.error.code, "not_admin");
  }
  const bad = await api("/api/hosts", { method: "POST", body: JSON.stringify({ name: "My Mac" }), headers: { "content-type": "application/json" }, expect: 400 });
  assert.equal(bad.error.code, "bad_name");
  const script = await (await fetch(`${http}/join.sh`)).text();
  assert.match(script, /hearth-agent join/);
  assert.doesNotMatch(script, /hj_[a-z0-9]{8}/, "the script holds no join code");
});

test("a Mac joins with one line and runs the simulators chosen for it", { skip: !mac && "needs macOS and HEARTH_E2E_HOSTS=1 (./run-hosts.sh)", timeout: 1_800_000 }, async () => {
  await api(`/api/hosts/${NAME}`, { method: "DELETE" }).catch(() => {});
  const created = await api("/api/hosts", { method: "POST", body: JSON.stringify({ name: NAME }), headers: { "content-type": "application/json" }, expect: 201 });
  assert.match(created.joinCode, /^hj_/);
  assert.equal((await host()).status, "waiting");

  // The exact line the UI shows, plus test-only options: no login service, a spare port, and
  // settings in a temporary folder.
  const line = `curl -fsSL ${http}/join.sh | sh -s -- ${http} ${created.joinCode} --no-service --port ${PORT}`;
  const out = execFileSync("sh", ["-c", line], { env: { ...process.env, XDG_CONFIG_HOME: config }, encoding: "utf8" });
  assert.match(out, new RegExp(`Joined as host "${NAME}"`));
  const settings = join(config, "hearth-agent");
  assert.match(readFileSync(join(settings, "agent.toml"), "utf8"), /managed = true/);
  assert.equal(statSync(join(settings, "token")).mode & 0o077, 0, "the token is private");

  // The code works once.
  const again = await fetch(`${http}/internal/agent/join`, { method: "POST", body: JSON.stringify({ code: created.joinCode }), headers: { "content-type": "application/json" } });
  assert.equal(again.status, 401);

  agent = spawn("hearth-agent", ["--config", join(settings, "agent.toml"), "run"], { stdio: ["ignore", "inherit", "inherit"] });
  const online = await eventually(async () => {
    const h = await host();
    return h.status === "online" && h.facts && h.reachable === true ? h : null;
  }, { timeout: 120_000, what: "the Mac to come online, report what it can run and be reachable" });
  assert.equal(online.facts.os, "macos");
  assert.ok(online.capacity >= 1, "a capacity from cores and memory");
  assert.ok(online.facts.iosDeviceTypes.includes(DEVICE_TYPE), `${DEVICE_TYPE} is available`);
  const runtime = online.facts.iosRuntimes.at(-1);

  // Plans that cannot work are refused with a reason.
  const tooMany = await api(`/api/hosts/${NAME}/plan`, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ devices: [{ platform: "ios", deviceType: DEVICE_TYPE, runtime, count: online.capacity + 1 }] }),
    expect: 400,
  });
  assert.equal(tooMany.error.code, "plan_does_not_fit");
  const noRuntime = await api(`/api/hosts/${NAME}/plan`, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ devices: [{ platform: "ios", deviceType: DEVICE_TYPE, runtime: "iOS 9.0", count: 1 }] }),
    expect: 400,
  });
  assert.match(noRuntime.error.message, /not installed/);

  // One simulator: a pool appears and the device comes up.
  const planned = await api(`/api/hosts/${NAME}/plan`, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ devices: [{ platform: "ios", deviceType: DEVICE_TYPE, runtime, count: 1 }] }),
  });
  const pool = planned.plan[0].pool;
  assert.match(pool, /^iphone/);
  await eventually(async () => (await pools()).find((p) => p.name === pool && p.ready === 1), { timeout: 900_000, every: 5000, what: `a ready device in ${pool}` });

  // A test runs on it.
  const app = existsSync(new URL("../fixtures/out/HearthDemo.app.zip", import.meta.url))
    ? await api("/api/apps", { method: "POST", body: readFileSync(new URL("../fixtures/out/HearthDemo.app.zip", import.meta.url)), headers: { "x-filename": "HearthDemo.app.zip" } })
    : null;
  assert.ok(app, "run fixtures/build-apps.sh first");
  const url = new URL(http);
  const driver = await remote({
    protocol: url.protocol.replace(":", ""), hostname: url.hostname, port: Number(url.port || 80), path: "/wd/hub",
    user: "team", key, logLevel: "warn", connectionRetryTimeout: 600_000, connectionRetryCount: 0,
    capabilities: { platformName: "iOS", "appium:app": app.ref, "hearth:options": { pool } },
  });
  const id = driver.sessionId;
  try {
    const button = await driver.$("~tap");
    await button.click();
    assert.equal(await (await driver.$("~status")).getText(), "Tapped 1");
    // While busy: drain. The session keeps going; the host shows it is draining.
    await api(`/api/hosts/${NAME}/drain`, { method: "POST" });
    await eventually(async () => (await host()).status === "draining", { what: "draining while busy" });
    await button.click();
    assert.equal(await (await driver.$("~status")).getText(), "Tapped 2");
  } finally {
    await driver.deleteSession();
  }
  assert.equal((await finished(id)).state, "done");
  await eventually(async () => (await host()).status === "drained", { timeout: 300_000, what: "drained once the session ended" });
  const drainedPool = (await pools()).find((p) => p.name === pool);
  assert.equal(drainedPool.ready, 0, "a draining host offers no devices");

  // Resume, then shrink to nothing: the simulator is removed from the Mac.
  await api(`/api/hosts/${NAME}/resume`, { method: "POST" });
  await eventually(async () => (await pools()).find((p) => p.name === pool && p.ready === 1), { timeout: 300_000, what: "the device back after resume" });
  await api(`/api/hosts/${NAME}/plan`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ devices: [] }) });
  await eventually(async () => (await host()).devices.length === 0, { timeout: 300_000, what: "the device removed" });
  await eventually(async () => !(await pools()).some((p) => p.name === pool), { what: "the unused pool removed" });

  // Removing the host revokes its token.
  const removed = await api(`/api/hosts/${NAME}`, { method: "DELETE" });
  assert.equal(removed.removed, NAME);
  await api(`/api/hosts/${NAME}`, { expect: 404 });
  const token = readFileSync(join(settings, "token"), "utf8").trim();
  const hb = await fetch(`${http}/internal/agent/heartbeat`, { method: "POST", headers: { authorization: `Bearer ${token}`, "content-type": "application/json" }, body: "{}" });
  assert.equal(hb.status, 401);
});
