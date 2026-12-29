// A heads-up (`POST /api/pools/{name}/prepare`): browsers are ready before the sessions come.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { firefox } from "playwright";
import { api, eventually, key, page, ws } from "./farm.mjs";
import { kubectl, noKube } from "./kube.mjs";

const POOL = "firefox";
const ID = "e2e-prepare";
const prepare = (body, opts = {}) =>
  api(`/api/pools/${opts.pool ?? POOL}/prepare`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
    expect: 202,
    ...opts,
  });
const pool = async () => (await api("/api/pools")).find((p) => p.name === POOL);

after(() => prepare({ sessions: 0, id: ID }));

test("a heads-up that makes no sense is refused", async () => {
  const bad = [
    { sessions: 0 },
    { sessions: -1 },
    { sessions: 1, seconds: 901 },
    { sessions: 1, id: "a b" },
    { sessions: 1, second: 60 },
  ];
  for (const body of bad) {
    assert.equal((await prepare(body, { expect: 400 })).error.code, "bad_prepare");
  }
  assert.equal((await prepare({ sessions: 1 }, { pool: "nope", expect: 404 })).error.code, "not_found");
  assert.equal((await prepare({ sessions: 1 }, { auth: null, expect: 401 })).error.code, "missing_key");
});

test("a heads-up can be replaced and withdrawn", async () => {
  await prepare({ sessions: 2, id: ID });
  assert.equal((await prepare({ sessions: 1, id: ID })).sessions, 1);
  assert.equal((await pool()).expected, 1);
  assert.equal((await prepare({ sessions: 0, id: ID })).sessions, 0);
  assert.equal((await pool()).expected, undefined);
});

test("a team gets no more than its own limit", { skip: !process.env.HEARTH_LIMITED_KEY }, async () => {
  const auth = process.env.HEARTH_LIMITED_KEY;
  assert.equal((await prepare({ sessions: 5, id: ID }, { auth })).sessions, 1);
  assert.equal((await prepare({ sessions: 5, id: "another" }, { auth })).sessions, 0);
  await prepare({ sessions: 0, id: ID }, { auth });
});

test("announced sessions find their browsers ready", async () => {
  // One more than the pool has idle, so that the farm has to act.
  const n = (await pool()).ready + 2;
  await prepare({ sessions: n, id: ID });
  await eventually(async () => (await pool()).ready >= n, { every: 250, what: `${n} browsers ready` });
  const waits = await Promise.all(
    Array.from({ length: n }, async () => {
      const t = Date.now();
      const browser = await firefox.connect(`${ws}/playwright/firefox?token=${key}`);
      const waited = Date.now() - t;
      const p = await (await browser.newContext()).newPage();
      await p.goto(page("ready"));
      assert.equal(await p.title(), "hearth");
      await browser.close();
      return waited;
    }),
  );
  console.log(`connected after ${waits.sort((a, b) => a - b).join(", ")} ms`);
  // The sessions came: nothing is expected any more, so nothing is kept for them.
  assert.equal((await pool()).expected, undefined);
});

test("warmBusyPercent takes 0 to 200", { skip: noKube }, () => {
  const apply = (warmBusyPercent) =>
    kubectl(["apply", "--dry-run=server", "-f", "-"], {
      input: JSON.stringify({
        apiVersion: "hearth.testzeus.com/v1alpha1",
        kind: "BrowserPool",
        metadata: { name: "e2e-spares" },
        spec: { engine: "chromium", playwrightVersion: "1.65", warmBusyPercent },
      }),
    });
  for (const good of [0, 50, 200]) apply(good);
  assert.throws(() => apply(201), (e) => /200/.test(e.stderr));
});
