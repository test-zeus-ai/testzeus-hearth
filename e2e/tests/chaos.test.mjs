// Failure scenarios. Needs kubectl access to the farm's namespace; skipped otherwise.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import { chromium } from "playwright";
import { Builder } from "selenium-webdriver";
import chrome from "selenium-webdriver/chrome.js";
import { api, eventually, finished, http, key, named, newest, page, sleep, ws } from "./farm.mjs";

const ns = process.env.HEARTH_NAMESPACE ?? "hearth";
const kubectl = (...args) => execFileSync("kubectl", ["-n", ns, ...args], { encoding: "utf8" });
let canKube = false;
try {
  kubectl("get", "pods");
  canKube = !process.env.HEARTH_SKIP_CHAOS;
} catch {}
const skip = !canKube && "needs kubectl access (or HEARTH_SKIP_CHAOS is set)";

async function workingSession() {
  const b = await chromium.connect(`${ws}/playwright/chromium?token=${key}`);
  const p = await b.newPage();
  await p.goto(page("still burning"));
  assert.equal(await p.title(), "hearth");
  await b.close();
}

test("a browser pod killed mid-session fails the session and frees the slot", { skip }, async () => {
  const before = (await api("/api/me")).activeSessions;
  const b = await chromium.connect(`${ws}/playwright/chromium?token=${key}`);
  await (await b.newPage()).goto(page());
  const s = await eventually(async () => newest((x) => x.state === "running"), { what: "a running session" });
  const gone = new Promise((r) => b.once("disconnected", r));
  kubectl("delete", "pod", s.pod, "--grace-period=0", "--force", "--wait=false");
  await gone;
  const failed = await eventually(async () => {
    const x = await api(`/api/sessions/${s.id}`);
    return x.state === "failed" ? x : null;
  }, { what: "the session to be marked failed" });
  assert.match(failed.error, /went away/);
  await eventually(async () => (await api("/api/me")).activeSessions <= before, { what: "the slot to come back" });
  await workingSession();
});

test("a WebDriver that hangs cannot keep its session", { skip }, async (t) => {
  const name = `e2e hung driver ${Date.now()}`;
  const options = new chrome.Options();
  options.set("hearth:options", { name });
  const hub = http.replace("://", `://team:${key}@`) + "/wd/hub";
  const driver = await new Builder().usingServer(hub).forBrowser("chrome").setChromeOptions(options).build();
  let quit;
  const leave = () => (quit ??= driver.quit());
  t.after(() => leave().catch(() => {}));
  const s = await named(name);
  const freeze = 'for p in /proc/[0-9]*; do [ "$(cat $p/comm)" = chromedriver ] && kill -STOP "${p#/proc/}" && echo frozen; done; true';
  assert.match(kubectl("exec", s.pod, "--", "sh", "-c", freeze), /frozen/);
  await leave();
  const ended = await finished(s.id, 30_000);
  assert.equal(ended.state, "done", ended.error);
  await eventually(
    async () => !kubectl("get", "pods", "-o", "name").includes(s.pod),
    { timeout: 60_000, what: "the pod to leave" },
  );
});

let store = "";
try {
  store = canKube ? kubectl("get", "deploy/hearth-s3", "-o", "name").trim() : "";
} catch {}

const needsStore = skip || (!store && "needs the bundled artifact store");

test("a session whose video is lost says so and is still done", { skip: needsStore, timeout: 900_000 }, async (t) => {
  const recorded = async (name) => {
    const headers = { "x-hearth-name": name };
    const b = await chromium.connect(`${ws}/playwright/chromium?token=${key}`, { headers });
    await (await b.newPage()).goto(page("a test that went well"));
    await sleep(2000);
    await b.close();
    return (await named(name)).id;
  };
  t.after(() => kubectl("scale", store, "--replicas=1")); // also when the test is stopped halfway
  kubectl("scale", store, "--replicas=0");
  kubectl("wait", "--for=delete", "pod", "-l", "app.kubernetes.io/component=s3", "--timeout=60s");
  // Three attempts, each given up after about a minute.
  const lost = await finished(await recorded(`e2e lost video ${Date.now()}`), 300_000);
  assert.equal(lost.state, "done", lost.error);
  assert.match(lost.artifactError, /^video\.mp4 was not saved: /);
  assert.deepEqual(lost.artifacts, []);

  kubectl("scale", store, "--replicas=1");
  kubectl("rollout", "status", store, "--timeout=180s");
  // The store takes connections a little before it can keep files.
  const kept = await eventually(async () => {
    const s = await finished(await recorded(`e2e kept video ${Date.now()}`), 300_000);
    return s.artifactError ? null : s;
  }, { timeout: 120_000, what: "a session to keep its video again" });
  assert.deepEqual(kept.artifacts, ["video.mp4"]);
});

test("the farm recovers when Redis restarts and loses its state", { skip }, async () => {
  kubectl("rollout", "restart", "deploy/hearth-redis");
  kubectl("rollout", "status", "deploy/hearth-redis", "--timeout=120s");
  // The operator republishes pools and keys; idle pods register again.
  await eventually(async () => {
    try {
      await workingSession();
      return true;
    } catch {
      return false;
    }
  }, { timeout: 180_000, every: 5000, what: "sessions to work after a Redis restart" });
});

test("a session outlives the gateway that carries it", { skip }, async () => {
  const gateways = () =>
    kubectl("get", "pods", "-l", "app.kubernetes.io/component=gateway", "-o", "name").trim().split("\n");
  const old = gateways();
  const b = await chromium.connect(`${ws}/playwright/chromium?token=${key}`);
  const p = await b.newPage();
  await p.goto(page("before"));
  kubectl("rollout", "restart", "deploy/hearth-gateway");
  kubectl("rollout", "status", "deploy/hearth-gateway", "--timeout=180s");
  // A stopping gateway takes connections for 10 more seconds; by now it only has its open ones.
  await sleep(18_000);
  assert.ok(b.isConnected(), "the session was cut");
  await p.goto(page("after"));
  assert.equal(await p.textContent("h1"), "after");
  assert.ok(gateways().some((g) => old.includes(g)), "the old gateway still carries the session");
  await workingSession();
  await b.close();
  await eventually(async () => !gateways().some((g) => old.includes(g)), {
    timeout: 60_000,
    what: "the old gateway to leave",
  });
});

test("sessions keep working after the operator and gateway restart", { skip }, async () => {
  kubectl("rollout", "restart", "deploy/hearth-operator", "deploy/hearth-gateway");
  kubectl("rollout", "status", "deploy/hearth-gateway", "--timeout=180s");
  await eventually(async () => {
    try {
      await workingSession();
      return true;
    } catch {
      return false;
    }
  }, { timeout: 180_000, every: 5000, what: "sessions to work after restarts" });
});
