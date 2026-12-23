// Shared helpers for the end-to-end suite. Point it at a farm:
//   HEARTH_URL=http://localhost:8080 HEARTH_KEY=hth_... npm test
import assert from "node:assert/strict";

export const http = (process.env.HEARTH_URL ?? "http://localhost:8080").replace(/\/$/, "");
export const ws = http.replace(/^http/, "ws");
export const key = process.env.HEARTH_KEY;
assert.ok(key, "set HEARTH_KEY to a team's API key");

export const page = (text = "Ember says hi") =>
  `data:text/html,<title>hearth</title><h1 style="font:64px sans-serif">${encodeURIComponent(text)}</h1>`;

export async function api(path, { method = "GET", body, headers = {}, auth = key, expect = 200 } = {}) {
  const res = await fetch(`${http}${path}`, {
    method,
    body,
    headers: { ...(auth ? { authorization: `Bearer ${auth}` } : {}), ...headers },
  });
  const text = await res.text();
  assert.equal(res.status, expect, `${method} ${path} -> ${res.status} ${text}`);
  try {
    return text ? JSON.parse(text) : null;
  } catch {
    return text;
  }
}

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Polls until `fn` returns a truthy value or the time runs out. */
export async function eventually(fn, { timeout = 90_000, every = 1500, what = "condition" } = {}) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    last = await fn();
    if (last) return last;
    await sleep(every);
  }
  assert.fail(`timed out waiting for ${what}; last value: ${JSON.stringify(last)}`);
}

/** Waits for a session to finish and returns it. */
export async function finished(id, timeout = 120_000) {
  return eventually(
    async () => {
      const s = await api(`/api/sessions/${id}`);
      return ["done", "failed"].includes(s.state) ? s : null;
    },
    { timeout, what: `session ${id} to finish` },
  );
}

/** The newest session of the team, optionally filtered. */
export async function newest(filter = () => true) {
  const all = await api("/api/sessions?limit=50");
  return all.find(filter);
}

/** The session with this name, so that a test never looks at another test's. */
export async function named(name) {
  const found = await api(`/api/sessions?name=${encodeURIComponent(name)}`);
  assert.equal(found.length, 1, `sessions named ${name}: ${found.length}`);
  return found[0];
}

/** Sends a WebSocket handshake and returns the HTTP answer when the server refuses to upgrade. */
export async function refusedUpgrade(path) {
  const { request } = await import("node:http");
  const url = new URL(path, http);
  return new Promise((resolve, reject) => {
    const req = request(url, {
      headers: {
        connection: "Upgrade",
        upgrade: "websocket",
        "sec-websocket-version": "13",
        "sec-websocket-key": "dGhlIHNhbXBsZSBub25jZQ==",
      },
    });
    req.on("upgrade", (res, socket) => {
      socket.destroy();
      reject(new Error(`expected a refusal, got ${res.statusCode}`));
    });
    req.on("response", (res) => {
      let body = "";
      res.on("data", (c) => (body += c));
      res.on("end", () => resolve({ status: res.statusCode, headers: res.headers, body }));
    });
    req.on("error", reject);
    req.end();
  });
}
