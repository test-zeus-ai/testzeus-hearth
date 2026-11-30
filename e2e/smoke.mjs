// End-to-end check against a running farm.
//   HEARTH_URL=ws://localhost:8080 HEARTH_KEY=hth_... node smoke.mjs
import assert from "node:assert/strict";
import { chromium, firefox, webkit } from "playwright";

const base = process.env.HEARTH_URL ?? "ws://localhost:8080";
const key = process.env.HEARTH_KEY;
assert.ok(key, "set HEARTH_KEY");
const http = base.replace(/^ws/, "http");
const api = (path) =>
  fetch(`${http}${path}`, { headers: { authorization: `Bearer ${key}` } }).then(async (r) => {
    assert.equal(r.status, 200, `${path} -> ${r.status} ${await r.clone().text()}`);
    return r.json();
  });

const page = `data:text/html,<title>hearth</title><h1 style="font:64px sans-serif">Ember says hi</h1>`;

async function oneSession(type) {
  const started = Date.now();
  const browser = await type.connect(`${base}/playwright/${type.name()}?token=${key}`);
  const context = await browser.newContext(); // a whole browser per session: newContext works
  const p = await context.newPage();
  await p.goto(page);
  assert.equal(await p.title(), "hearth");
  await p.waitForTimeout(1500); // a little footage for the video
  await browser.close();
  return Date.now() - started;
}

async function main() {
  const me = await api("/api/me");
  console.log("team:", me.team);

  for (const type of [chromium, firefox, webkit]) {
    const ms = await oneSession(type);
    console.log(`${type.name()}: ok in ${ms} ms`);
  }

  // More sessions than warm pods: the rest queue, the pool grows, all finish.
  const burst = Number(process.env.HEARTH_BURST ?? 4);
  const times = await Promise.all(Array.from({ length: burst }, () => oneSession(chromium)));
  console.log(`burst of ${burst} chromium sessions: ${times.join(", ")} ms`);

  // A wrong client version is refused before the WebSocket opens.
  await assert.rejects(
    chromium.connect(`${base}/playwright/chromium?token=${key}&version=1.10`),
    /runs Playwright 1\.64 for chromium, not 1\.10/,
  );
  await assert.rejects(chromium.connect(`${base}/playwright/chromium?token=nope`), /401|not known/);

  // Artifacts land after the pod finishes uploading.
  const deadline = Date.now() + 60_000;
  let done = [];
  while (Date.now() < deadline) {
    const sessions = await api("/api/sessions?limit=20");
    done = sessions.filter((s) => s.state === "done" && s.artifacts.includes("video.mp4"));
    if (done.length >= 3 + burst) break;
    await new Promise((r) => setTimeout(r, 2000));
  }
  assert.ok(done.length >= 3 + burst, `only ${done.length} sessions finished with a video`);
  const video = await fetch(`${http}/api/sessions/${done[0].id}/artifacts/video.mp4`, {
    headers: { authorization: `Bearer ${key}` },
  });
  assert.equal(video.status, 200);
  const bytes = (await video.arrayBuffer()).byteLength;
  assert.ok(bytes > 10_000, `video is only ${bytes} bytes`);
  console.log(`artifacts ok: ${done.length} sessions with video, latest ${bytes} bytes`);
  console.log("PASS");
}

main().catch((e) => {
  console.error("FAIL", e);
  process.exit(1);
});
