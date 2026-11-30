// The web UI against the real farm: a person signs in, watches a running session, takes control
// and types into it, stops it, and plays the recording of a finished one.
import assert from "node:assert/strict";
import { test } from "node:test";
import { chromium } from "playwright";
import { eventually, finished, http, key, page, ws } from "./farm.mjs";

test("a person signs in, watches, takes control, stops and replays a session", async () => {
  // The session under test: a farm browser driven by a "runner".
  const runner = await chromium.connect(`${ws}/playwright/chromium?token=${key}`);
  const target = await runner.newPage();
  await target.goto(page("watch me") + encodeURIComponent('<input id="q" autofocus style="font-size:48px;width:90%">'));
  await target.locator("#q").focus();

  // The person: a local browser on the UI.
  const local = await chromium.launch();
  const ui = await (await local.newContext({ viewport: { width: 1440, height: 900 } })).newPage();
  try {
    await ui.goto(http);
    await ui.getByLabel("API key").fill(key);
    await ui.getByRole("button", { name: "Sign in" }).click();
    await ui.getByRole("heading", { name: "Sessions", level: 1 }).waitFor();

    // Open the running session from the list.
    const running = ui.getByRole("link", { name: /session / }).first();
    await running.click();
    const live = ui.locator(".live__img");
    await live.waitFor();
    await eventually(async () => (await live.evaluate((img) => img.naturalWidth)) > 0, { timeout: 30_000, what: "live frames in the UI" });

    // Take control and type: the text lands in the farm browser.
    await ui.getByRole("button", { name: "Take control" }).click();
    const surface = ui.getByRole("application");
    await surface.waitFor();
    await surface.focus();
    await ui.keyboard.type("hi");
    await eventually(async () => (await target.locator("#q").inputValue()).includes("hi"), { timeout: 30_000, what: "typed text to reach the farm browser" });

    // Stop it from the UI.
    const url = ui.url();
    const id = url.split("/sessions/")[1];
    const closed = new Promise((r) => runner.once("disconnected", r));
    await ui.getByRole("button", { name: "Stop session" }).click();
    await ui.getByRole("group", { name: "Confirm stop" }).getByRole("button", { name: "Yes, stop" }).click();
    await closed;
    const done = await finished(id);
    assert.equal(done.state, "failed");

    // The recording plays.
    await ui.reload();
    const video = ui.locator("video");
    await video.waitFor({ timeout: 60_000 });
    await eventually(async () => (await video.evaluate((v) => v.readyState)) >= 1, { timeout: 30_000, what: "the video to load" });
    assert.ok((await video.evaluate((v) => v.duration)) > 0);
  } finally {
    await local.close();
    await runner.close().catch(() => {});
  }
});

test("the UI is served with a CSP and no framing", async () => {
  const res = await fetch(`${http}/`);
  assert.equal(res.status, 200);
  assert.match(res.headers.get("content-security-policy") ?? "", /frame-ancestors 'none'/);
  assert.equal(res.headers.get("x-frame-options"), "DENY");
  const spa = await fetch(`${http}/sessions/whatever`);
  assert.equal(spa.status, 200);
  assert.match(await spa.text(), /<div id="root"|<div id="app"|<script/);
});
