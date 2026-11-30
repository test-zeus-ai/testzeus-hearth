import assert from "node:assert/strict";
import { test } from "node:test";
import { chromium } from "playwright";
import { api, ws } from "./farm.mjs";

const limited = process.env.HEARTH_LIMITED_KEY; // a team with maxSessions: 1

test("a team at its limit is refused with 429 and Retry-After", { skip: !limited && "set HEARTH_LIMITED_KEY" }, async () => {
  const first = await chromium.connect(`${ws}/playwright/chromium?token=${limited}`);
  try {
    const me = await api("/api/me", { auth: limited });
    assert.equal(me.maxSessions, 1);
    assert.equal(me.activeSessions, 1);
    const res = await fetch(`${ws.replace(/^ws/, "http")}/playwright/chromium?token=${limited}`, {
      headers: { connection: "Upgrade", upgrade: "websocket", "sec-websocket-version": "13", "sec-websocket-key": "dGhlIHNhbXBsZSBub25jZQ==" },
    });
    assert.equal(res.status, 429);
    assert.ok(res.headers.get("retry-after"));
    assert.match((await res.json()).error.message, /limit of 1/);
  } finally {
    await first.close();
  }
});

test("a team's slot comes back after its session ends", { skip: !limited && "set HEARTH_LIMITED_KEY" }, async () => {
  let me;
  for (let i = 0; i < 40; i++) {
    me = await api("/api/me", { auth: limited });
    if (me.activeSessions === 0) break;
    await new Promise((r) => setTimeout(r, 1000));
  }
  assert.equal(me.activeSessions, 0);
  const b = await chromium.connect(`${ws}/playwright/chromium?token=${limited}`);
  await b.close();
});
