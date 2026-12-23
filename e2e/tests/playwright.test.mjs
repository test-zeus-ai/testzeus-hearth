import assert from "node:assert/strict";
import { test } from "node:test";
import { stripVTControlCharacters } from "node:util";
import { chromium, firefox, webkit } from "playwright";
import { api, eventually, finished, key, named, newest, page, refusedUpgrade, ws } from "./farm.mjs";
import { kubectl, noKube } from "./kube.mjs";

const connect = (type, extra = "") => type.connect(`${ws}/playwright/${type.name()}?token=${key}${extra}`);

for (const type of [chromium, firefox, webkit]) {
  test(`${type.name()}: a whole browser per session, with a video`, async () => {
    const browser = await connect(type);
    const context = await browser.newContext({ viewport: { width: 1000, height: 600 } });
    const p = await context.newPage();
    await p.goto(page(`hello from ${type.name()}`));
    assert.equal(await p.title(), "hearth");
    const second = await browser.newContext(); // several contexts work
    await (await second.newPage()).goto(page("second"));
    await p.waitForTimeout(1200);
    await browser.close();
    const s = await newest((x) => x.engine === type.name() && x.protocol === "playwright");
    const done = await finished(s.id);
    assert.equal(done.state, "done", done.error);
    assert.ok(done.artifacts.includes("video.mp4"), `artifacts: ${done.artifacts}`);
  });
}

test("a headless launch is honoured and has no video", async () => {
  const browser = await chromium.connect(`${ws}/playwright/chromium?token=${key}`, {
    headers: { "x-playwright-launch-options": JSON.stringify({ headless: true }) },
  });
  const p = await browser.newPage();
  await p.goto(page());
  await browser.close();
  const s = await finished((await newest((x) => x.engine === "chromium")).id);
  assert.equal(s.state, "done");
  assert.ok(!s.artifacts.includes("video.mp4"));
});

const byHeader = (extra) => (name) =>
  chromium.connect(`${ws}/playwright/chromium?token=${key}`, { headers: { "x-hearth-name": name, ...extra } });

for (const [how, open] of [
  ["the header", byHeader({ "x-hearth-video": "off" })],
  ["the URL", (name) => connect(chromium, `&name=${encodeURIComponent(name)}&video=off`)],
  ["the URL, said twice", (name) => connect(chromium, `&name=${encodeURIComponent(name)}&video=off&video=on`)],
  ["the URL, over CDP", (name) =>
    chromium.connectOverCDP(`${ws}/cdp/chromium?token=${key}&name=${encodeURIComponent(name)}&video=off`)],
]) {
  test(`a session can turn its recording off with ${how} and stay headed`, async (t) => {
    const name = `e2e unrecorded ${how} ${Date.now()}`;
    const browser = await open(name);
    t.after(() => browser.close()); // an open connection would keep a failed run from ending
    const p = await browser.newPage();
    await p.goto(page());
    assert.ok(!(await p.evaluate(() => navigator.userAgent)).includes("Headless"));
    const { id, pod } = await named(name);
    // The pod's own word: an unwanted video that is made and then thrown away would look the same
    // in the API.
    if (!noKube) {
      const started = () => stripVTControlCharacters(kubectl(["logs", pod])).match(/.*session started.*/)?.[0];
      const log = await eventually(started, {
        what: "the pod's log line",
      });
      assert.match(log, /recording=false/);
    }
    await p.waitForTimeout(1200);
    await browser.close();
    const s = await finished(id);
    assert.equal(s.state, "done", s.error);
    assert.equal(s.video, "off");
    assert.deepEqual(s.artifacts, []);
  });
}

test("a video setting the farm does not know is refused", async () => {
  await assert.rejects(connect(chromium, "&video=no"), /400|use on or off/);
  await assert.rejects(connect(chromium, "&video=off&video=no"), /400|use on or off/);
});

test("more sessions than warm browsers queue and all finish", async () => {
  const n = Number(process.env.HEARTH_BURST ?? 5);
  const times = await Promise.all(
    Array.from({ length: n }, async () => {
      const t = Date.now();
      const b = await connect(chromium);
      const p = await b.newPage();
      await p.goto(page());
      await b.close();
      return Date.now() - t;
    }),
  );
  assert.equal(times.length, n);
});

test("a named session can be found by its name", async () => {
  const name = `e2e name ${Date.now()}`;
  const browser = await chromium.connect(`${ws}/playwright/chromium?token=${key}`, {
    headers: { "x-hearth-name": name },
  });
  await (await browser.newPage()).goto(page());
  await browser.close();
  const byName = await api(`/api/sessions?name=${encodeURIComponent(name)}`);
  assert.equal(byName.length, 1);
  assert.equal(byName[0].name, name);
  const viaQuery = `e2e query ${Date.now()}`;
  const b2 = await connect(chromium, `&name=${encodeURIComponent(viaQuery)}`);
  await b2.close();
  assert.equal((await api(`/api/sessions?name=${encodeURIComponent(viaQuery)}`)).length, 1);
  // Filters apply before the limit: an older session is still found with limit=1.
  const later = await connect(chromium, `&name=${encodeURIComponent(`${name} later`)}`);
  await later.close();
  const older = await api(`/api/sessions?name=${encodeURIComponent(name)}&limit=1`);
  assert.equal(older.length, 1);
  assert.equal(older[0].name, name);
});

test("a client on another Playwright version is refused before connecting", async () => {
  await assert.rejects(connect(chromium, "&version=1.10"), /runs Playwright 1\.65 for chromium, not 1\.10/);
});

test("an unknown engine or key is refused", async () => {
  await assert.rejects(chromium.connect(`${ws}/playwright/chromium?token=hth_nope`), /401|not known/);
  const res = await refusedUpgrade(`/playwright/edge?token=${key}`);
  assert.equal(res.status, 404);
});

test("the video downloads and is a real MP4", async () => {
  const s = await newest((x) => x.state === "done" && x.artifacts.includes("video.mp4"));
  const res = await fetch(`${ws.replace(/^ws/, "http")}/api/sessions/${s.id}/artifacts/video.mp4`, {
    headers: { authorization: `Bearer ${key}` },
  });
  assert.equal(res.status, 200);
  const buf = Buffer.from(await res.arrayBuffer());
  // A second or two of a still page is a few KB once finalized; the box checks below prove it is a
  // real, complete MP4.
  assert.ok(buf.length > 4_000, `only ${buf.length} bytes`);
  assert.equal(buf.subarray(4, 8).toString(), "ftyp");
  // Finalized: the index comes first and there are no fragments, so players know the length.
  assert.equal(buf.indexOf("moof"), -1, "the recording is still fragmented");
  assert.ok(buf.indexOf("moov") < buf.indexOf("mdat"), "the index is not at the start");
  await api(`/api/sessions/${s.id}/artifacts/nope.mp4`, { expect: 404 });
});
