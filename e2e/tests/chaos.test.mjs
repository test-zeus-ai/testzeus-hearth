// Failure scenarios. Needs kubectl access to the farm's namespace; skipped otherwise.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import { chromium } from "playwright";
import { api, eventually, key, newest, page, ws } from "./farm.mjs";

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
