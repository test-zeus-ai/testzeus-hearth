import assert from "node:assert/strict";
import { test } from "node:test";
import { Builder, By } from "selenium-webdriver";
import chrome from "selenium-webdriver/chrome.js";
import firefox from "selenium-webdriver/firefox.js";
import { api, finished, http, key, named, newest, page } from "./farm.mjs";

// Selenium clients put the key in the URL as basic-auth credentials.
const hub = http.replace("://", `://team:${key}@`) + "/wd/hub";

for (const [name, options] of [
  ["chrome", new chrome.Options()],
  ["firefox", new firefox.Options()],
]) {
  test(`Selenium ${name}: find, type, screenshot, quit`, async () => {
    const driver = await new Builder().usingServer(hub).forBrowser(name).setChromeOptions(options).setFirefoxOptions(options).build();
    try {
      await driver.get(page(`selenium ${name}`) + encodeURIComponent('<input id="q">'));
      assert.equal(await driver.getTitle(), "hearth");
      await driver.findElement(By.id("q")).sendKeys("ember");
      assert.equal(await driver.findElement(By.id("q")).getAttribute("value"), "ember");
      const png = await driver.takeScreenshot();
      assert.ok(png.length > 1000);
    } finally {
      await driver.quit();
    }
    const engine = name === "chrome" ? "chromium" : "firefox";
    const s = await finished((await newest((x) => x.protocol === "webdriver" && x.engine === engine)).id);
    assert.equal(s.state, "done", s.error);
    assert.ok(s.artifacts.includes("video.mp4"), `artifacts: ${s.artifacts}`);
  });
}

test("Selenium: hearth:options.name names the session", async () => {
  const name = `e2e selenium ${Date.now()}`;
  const options = new chrome.Options();
  options.set("hearth:options", { name });
  const driver = await new Builder().usingServer(hub).forBrowser("chrome").setChromeOptions(options).build();
  await driver.quit();
  const found = await api(`/api/sessions?name=${encodeURIComponent(name)}`);
  assert.equal(found.length, 1);
  assert.equal(found[0].protocol, "webdriver");
});

test("Selenium: hearth:options.video turns the recording off", async () => {
  const name = `e2e selenium unrecorded ${Date.now()}`;
  const options = new chrome.Options();
  options.set("hearth:options", { name, video: "off" });
  const driver = await new Builder().usingServer(hub).forBrowser("chrome").setChromeOptions(options).build();
  await driver.quit();
  const s = await finished((await named(name)).id);
  assert.equal(s.video, "off");
  assert.deepEqual(s.artifacts, []);
});

test("Selenium: a device session can not turn its recording off", async () => {
  const res = await fetch(`${http}/wd/hub/session`, {
    method: "POST",
    headers: { authorization: `Bearer ${key}`, "content-type": "application/json" },
    body: JSON.stringify({
      capabilities: { alwaysMatch: { platformName: "android", "hearth:options": { video: "off" } } },
    }),
  });
  assert.equal(res.status, 400);
  assert.match((await res.json()).value.message, /always recorded/);
});

test("Selenium: errors come back in W3C form", async () => {
  const res = await fetch(`${http}/wd/hub/session`, {
    method: "POST",
    headers: { authorization: `Bearer ${key}`, "content-type": "application/json" },
    body: JSON.stringify({ capabilities: { alwaysMatch: { browserName: "safari" } } }),
  });
  const body = await res.json();
  assert.equal(body.value.error, "session not created");
  assert.match(body.value.message, /safari/);
  const missing = await fetch(`${http}/wd/hub/session/nope/url`, { headers: { authorization: `Bearer ${key}` } });
  assert.equal(missing.status, 404);
  assert.equal((await missing.json()).value.error, "invalid session id");
});

test("Selenium: /wd/hub/status answers", async () => {
  const s = await api("/wd/hub/status", { auth: null });
  assert.equal(s.value.ready, true);
});
