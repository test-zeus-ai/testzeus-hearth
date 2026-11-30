import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { test } from "node:test";
import { api } from "./farm.mjs";

test("apps upload by content and list with a hearth:app reference", async () => {
  const bytes = Buffer.from(`not really an apk ${Date.now()}`);
  const sha = createHash("sha256").update(bytes).digest("hex");
  const app = await api("/api/apps", { method: "POST", body: bytes, headers: { "x-filename": "demo.apk" } });
  assert.equal(app.sha256, sha);
  assert.equal(app.ref, `hearth:app:${sha}`);
  const list = await api("/api/apps");
  assert.ok(list.some((a) => a.sha256 === sha));
  await api("/api/apps", { method: "POST", body: bytes, headers: { "x-filename": "demo.ipa" }, expect: 400 });
  await api("/api/apps", { method: "POST", body: Buffer.alloc(0), headers: { "x-filename": "x.apk" }, expect: 400 });
});

test("a device session with an app that was never uploaded is refused clearly", async () => {
  const res = await api("/wd/hub/session", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ capabilities: { alwaysMatch: { platformName: "Android", "appium:app": "https://example.com/x.apk" } } }),
    expect: 400,
  });
  assert.match(res.value.message, /upload the app first/);
});
