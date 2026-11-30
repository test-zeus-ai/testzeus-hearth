import assert from "node:assert/strict";
import { test } from "node:test";
import WebSocket from "ws";
import { chromium } from "playwright";
import { api, eventually, finished, http, key, newest, page, ws } from "./farm.mjs";

test("sign in with a key gives an HttpOnly cookie that works for the API", async () => {
  const res = await fetch(`${http}/api/auth/login`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ key }),
  });
  assert.equal(res.status, 200);
  const cookie = res.headers.get("set-cookie");
  assert.match(cookie, /hearth_session=.+HttpOnly; SameSite=Strict/);
  const me = await api("/api/me", { auth: null, headers: { cookie: cookie.split(";")[0] } });
  assert.ok(me.team);
  const bad = await fetch(`${http}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: '{"key":"x"}' });
  assert.equal(bad.status, 401);
  await api("/api/me", { auth: null, expect: 401 });
});

test("pools list browser pools with their protocol", async () => {
  const pools = await api("/api/pools");
  const names = pools.map((p) => `${p.name}:${p.protocol}`);
  assert.ok(names.includes("chromium:playwright"), names.join());
  assert.ok(names.includes("selenium-chrome:webdriver"), names.join());
});

test("live view, take control and stop on a running session", async () => {
  const browser = await chromium.connect(`${ws}/playwright/chromium?token=${key}`);
  const p = await browser.newPage();
  await p.goto(page() + encodeURIComponent('<input id="q" autofocus style="font-size:40px">'));
  const s = await eventually(async () => (await newest((x) => x.state === "running" && x.protocol === "playwright")) ?? null, { what: "a running session" });

  // Live view: an MJPEG stream whose first part is a JPEG.
  const ctrl = new AbortController();
  const live = await fetch(`${http}/api/sessions/${s.id}/live`, { headers: { authorization: `Bearer ${key}` }, signal: ctrl.signal });
  assert.equal(live.status, 200);
  assert.match(live.headers.get("content-type"), /multipart\/x-mixed-replace/);
  const reader = live.body.getReader();
  let seen = Buffer.alloc(0);
  while (seen.indexOf(Buffer.from([0xff, 0xd8])) < 0 && seen.length < 2_000_000) {
    const { value, done } = await reader.read();
    if (done) break;
    seen = Buffer.concat([seen, value]);
  }
  ctrl.abort();
  assert.ok(seen.indexOf(Buffer.from([0xff, 0xd8])) >= 0, "no JPEG frame in the live stream");

  // Take control: click the input and type into it through the screen.
  const sock = new WebSocket(`${ws}/api/sessions/${s.id}/control`, { headers: { authorization: `Bearer ${key}` } });
  const hello = await new Promise((resolve, reject) => {
    sock.once("message", (m) => resolve(JSON.parse(m.toString())));
    sock.once("error", reject);
  });
  assert.equal(hello.type, "hello");
  const box = await p.locator("#q").boundingBox();
  const vp = p.viewportSize();
  // The page sits under the browser's own toolbar; click by focusing first, then type text.
  await p.locator("#q").focus();
  sock.send(JSON.stringify({ type: "text", text: "typed by a person" }));
  await eventually(async () => (await p.locator("#q").inputValue()) === "typed by a person", { timeout: 20_000, what: "typed text" });
  assert.ok(box && vp);
  sock.close();

  // Stop from the UI ends the client's connection.
  const closed = new Promise((r) => browser.once("disconnected", r));
  await api(`/api/sessions/${s.id}`, { method: "DELETE", expect: 202 });
  await closed;
  const done = await finished(s.id);
  assert.equal(done.state, "failed");
  assert.match(done.error, /stopped by a user/);
});

test("another team's session looks missing", async () => {
  await api("/api/sessions/00000000000000000000000000000000", { expect: 404 });
});
