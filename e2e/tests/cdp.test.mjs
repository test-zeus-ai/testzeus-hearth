import assert from "node:assert/strict";
import { test } from "node:test";
import { chromium } from "playwright";
import { finished, key, newest, page, ws } from "./farm.mjs";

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

test("CDP is only offered for chromium", async () => {
  await assert.rejects(chromium.connectOverCDP(`${ws}/cdp/firefox?token=${key}`), /404|only available/);
});
