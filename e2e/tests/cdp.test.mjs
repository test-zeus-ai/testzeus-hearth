import assert from "node:assert/strict";
import { test } from "node:test";
import { chromium } from "playwright";
import { finished, key, named, newest, page, ws } from "./farm.mjs";

test("CDP: connectOverCDP drives a farm Chromium", async () => {
  const browser = await chromium.connectOverCDP(`${ws}/cdp/chromium?token=${key}`);
  const context = browser.contexts()[0] ?? (await browser.newContext());
  const p = await context.newPage();
  await p.goto(page("over CDP"));
  assert.equal(await p.title(), "hearth");
  const cdp = await context.newCDPSession(p);
  const { product } = await cdp.send("Browser.getVersion");
  assert.match(product, /Chrom/);
  await browser.close();
  const s = await finished((await newest((x) => x.protocol === "cdp")).id);
  assert.equal(s.state, "done", s.error);
  assert.ok(s.artifacts.includes("video.mp4"));
});

/** A page over CDP in a session with this name, and the browser's own CDP session. */
async function namedBrowser(t, name) {
  const url = `${ws}/cdp/chromium?token=${key}&video=off&name=${encodeURIComponent(name)}`;
  const browser = await chromium.connectOverCDP(url);
  t.after(() => browser.close());
  const context = browser.contexts()[0] ?? (await browser.newContext());
  await (await context.newPage()).goto(page("over CDP"));
  const gone = new Promise((resolve) => browser.once("disconnected", resolve));
  return { cdp: await browser.newBrowserCDPSession(), gone };
}

test("CDP: a browser the client closes is a session that went well", async (t) => {
  const name = `e2e cdp close ${Date.now()}`;
  const { cdp, gone } = await namedBrowser(t, name);
  await cdp.send("Browser.close").catch(() => {}); // the answer may be cut off
  await gone;
  const s = await finished((await named(name)).id);
  assert.equal(s.state, "done", s.error);
});

test("CDP: a browser that crashes fails the session", async (t) => {
  const name = `e2e cdp crash ${Date.now()}`;
  const { cdp, gone } = await namedBrowser(t, name);
  cdp.send("Browser.crash").catch(() => {}); // never answered
  await gone;
  const s = await finished((await named(name)).id);
  assert.equal(s.state, "failed");
  assert.match(s.error, /^browser exited unexpectedly \((signal|exit code) \d+\)/);
});

test("CDP is only offered for chromium", async () => {
  await assert.rejects(chromium.connectOverCDP(`${ws}/cdp/firefox?token=${key}`), /404|only available/);
});
