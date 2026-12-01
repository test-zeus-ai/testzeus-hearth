// An in-memory stand-in for the Hearth gateway's /api, mounted into Vite's dev and preview servers.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import type { IncomingMessage, Server, ServerResponse } from "node:http";
import type { Duplex } from "node:stream";
import { fileURLToPath } from "node:url";
import { WebSocketServer } from "ws";
import type { App, PlanLine, Pool, Session } from "../src/lib/types";
import { BROWSER_SCREEN, DEVICE_SCREEN, framesFor } from "./frames.ts";
import { makeApps, makePools, makeSessions, MOCK_KEY, MOCK_TEAM } from "./fixtures.ts";
import { applyPlan, issueJoinCode, makeHosts, PlanError, viewHost, type MockHost } from "./hosts.ts";

const COOKIE = "hearth_session";
const VIDEO = readFileSync(fileURLToPath(new URL("./fixtures/video.mp4", import.meta.url)));
const FRAME_MS = 200;

interface State {
  pools: Pool[];
  sessions: Session[];
  apps: App[];
  hosts: MockHost[];
  /** Every control message received, for debugging the take-control flow. */
  controlLog: unknown[];
}

export function createState(): State {
  return { pools: makePools(), sessions: makeSessions(), apps: makeApps(), hosts: makeHosts(), controlLog: [] };
}

const isDevice = (s: Session) => s.engine === "android" || s.engine === "ios";

function send(res: ServerResponse, status: number, body?: unknown, headers: Record<string, string> = {}): void {
  res.statusCode = status;
  for (const [k, v] of Object.entries(headers)) res.setHeader(k, v);
  if (body === undefined) {
    res.end();
    return;
  }
  res.setHeader("content-type", "application/json");
  res.end(JSON.stringify(body));
}

const fail = (res: ServerResponse, status: number, code: string, message: string) =>
  send(res, status, { error: { code, message } });

function authed(req: IncomingMessage): boolean {
  const auth = req.headers.authorization;
  if (auth?.startsWith("Bearer ") && auth.slice(7).trim() === MOCK_KEY) return true;
  const cookies = req.headers.cookie ?? "";
  return cookies.split(";").some((c) => c.trim() === `${COOKIE}=${MOCK_TEAM}`);
}

async function readBody(req: IncomingMessage, limit = 512 * 1024 * 1024): Promise<Buffer> {
  const chunks: Buffer[] = [];
  let size = 0;
  for await (const chunk of req) {
    size += (chunk as Buffer).length;
    if (size > limit) throw new Error("too large");
    chunks.push(chunk as Buffer);
  }
  return Buffer.concat(chunks);
}

function streamMjpeg(req: IncomingMessage, res: ServerResponse, s: Session): void {
  const frames = framesFor(s.id, isDevice(s));
  res.writeHead(200, {
    "content-type": "multipart/x-mixed-replace; boundary=frame",
    "cache-control": "no-store",
    connection: "close",
  });
  let i = 0;
  const push = () => {
    const f = frames[i % frames.length]!;
    i += 1;
    res.write(`--frame\r\nContent-Type: image/jpeg\r\nContent-Length: ${f.length}\r\n\r\n`);
    res.write(f);
    res.write("\r\n");
  };
  push();
  const t = setInterval(push, FRAME_MS);
  req.on("close", () => clearInterval(t));
}

function artifact(res: ServerResponse, s: Session, name: string): void {
  if (!s.artifacts.includes(name)) return fail(res, 404, "not_found", "no such artifact");
  if (name.endsWith(".mp4")) {
    res.writeHead(200, { "content-type": "video/mp4", "content-length": String(VIDEO.length), "accept-ranges": "none" });
    res.end(VIDEO);
    return;
  }
  const type = name.endsWith(".zip") ? "application/zip" : name.endsWith(".har") ? "application/json" : "text/plain";
  res.writeHead(200, { "content-type": type, "content-disposition": `attachment; filename="${name.split("/").pop()}"` });
  res.end(`mock artifact ${name} of session ${s.id}\n`);
}

function stopSession(state: State, s: Session): void {
  s.state = "finishing";
  s.endedMs = Date.now();
  setTimeout(() => {
    s.state = "done";
    s.artifacts = ["video.mp4", "trace.zip", "logs/browser.log"];
    s.artifactPrefix = `${s.team}/2026-11-30/${s.id}/`;
  }, 3000);
  state.pools = state.pools.map((p) => (p.name === s.pool ? { ...p, leased: Math.max(0, p.leased - 1) } : p));
}

async function uploadApp(state: State, req: IncomingMessage, res: ServerResponse): Promise<void> {
  const raw = req.headers["x-filename"];
  const name = typeof raw === "string" ? decodeURIComponent(raw).split(/[\\/]/).pop() ?? "" : "";
  if (!/\.(apk|zip)$/i.test(name)) return fail(res, 400, "bad_app", "upload an .apk or a simulator .app as .zip");
  const body = await readBody(req);
  if (body.length === 0) return fail(res, 400, "bad_app", "the file is empty");
  const sha256 = createHash("sha256").update(body).digest("hex");
  const app: App = { sha256, name, size: body.length, uploadedMs: Date.now(), ref: `hearth:app:${sha256}` };
  state.apps = [app, ...state.apps.filter((a) => a.sha256 !== sha256)];
  send(res, 200, app);
}

async function readJson(req: IncomingMessage): Promise<Record<string, unknown> | undefined> {
  try {
    const v: unknown = JSON.parse((await readBody(req, 64 * 1024)).toString() || "{}");
    return typeof v === "object" && v !== null ? (v as Record<string, unknown>) : undefined;
  } catch {
    return undefined;
  }
}

/** /api/hosts… for admins. */
async function hosts(state: State, req: IncomingMessage, res: ServerResponse, path: string, method: string): Promise<void> {
  if (path === "/api/hosts" && method === "GET") return send(res, 200, state.hosts.map((h) => viewHost(h)));
  if (path === "/api/hosts" && method === "POST") {
    const body = await readJson(req);
    const name = typeof body?.name === "string" ? body.name : "";
    const like = typeof body?.like === "string" ? body.like : undefined;
    if (!/^[a-z0-9-]{1,48}$/.test(name))
      return fail(res, 400, "bad_name", "use 1-48 lowercase letters, digits and dashes, like mac-mini-3");
    if (state.hosts.some((h) => h.name === name)) return fail(res, 409, "host_exists", `there is already a host called ${name}`);
    const template = like ? state.hosts.find((h) => h.name === like) : undefined;
    if (like && !template) return fail(res, 400, "unknown_host", `there is no host called ${like}`);
    const h: MockHost = { name, source: "farm", mode: "active", plan: template ? [...template.plan] : [], createdMs: Date.now(), devices: [] };
    const code = issueJoinCode(h);
    state.hosts = [...state.hosts, h];
    return send(res, 201, { host: h.name, ...code });
  }
  const m = /^\/api\/hosts\/([^/]+)(?:\/(join-code|plan|drain|resume))?$/.exec(path);
  const h = m ? state.hosts.find((x) => x.name === decodeURIComponent(m[1]!)) : undefined;
  if (!m || !h) return fail(res, 404, "not_found", "no such host");
  const action = m[2];
  if (!action && method === "GET") return send(res, 200, viewHost(h));
  if (h.source === "config" && method !== "GET")
    return fail(res, 409, "config_host", "this host is set in the Helm values; change it there");
  if (!action && method === "DELETE") {
    const stopped = h.devices.filter((d) => d.state === "leased").length;
    state.hosts = state.hosts.filter((x) => x !== h);
    return send(res, 200, { removed: true, stoppedSessions: stopped });
  }
  if (action === "join-code" && method === "POST") return send(res, 200, { host: h.name, ...issueJoinCode(h) });
  if (action === "drain" && method === "POST") {
    h.mode = "draining";
    return send(res, 200, viewHost(h));
  }
  if (action === "resume" && method === "POST") {
    h.mode = "active";
    return send(res, 200, viewHost(h));
  }
  if (action === "plan" && method === "PUT") {
    const body = await readJson(req);
    if (!Array.isArray(body?.devices)) return fail(res, 400, "bad_plan", "send {\"devices\": [...]}");
    if (!h.facts) return fail(res, 409, "not_joined", "connect the host first");
    try {
      state.pools = applyPlan(h, body.devices as PlanLine[], state.pools).pools;
    } catch (e) {
      if (e instanceof PlanError) return fail(res, 400, e.code, e.message);
      throw e;
    }
    return send(res, 200, viewHost(h));
  }
  return fail(res, 405, "method_not_allowed", "method not allowed");
}

/** Handles one /api request; returns false when the path is not ours. */
export async function handle(state: State, req: IncomingMessage, res: ServerResponse): Promise<boolean> {
  const url = new URL(req.url ?? "/", "http://mock");
  const path = url.pathname;
  const method = req.method ?? "GET";
  if (path === "/__mock/control-log") {
    send(res, 200, state.controlLog);
    return true;
  }
  if (path === "/__mock/reset" && method === "POST") {
    Object.assign(state, createState());
    send(res, 204);
    return true;
  }
  const join = /^\/__mock\/hosts\/([^/]+)\/join$/.exec(path);
  if (join && method === "POST") {
    // Pretend the Mac ran its join command now.
    const h = state.hosts.find((x) => x.name === decodeURIComponent(join[1]!));
    if (h) h.joinAtMs = Date.now();
    send(res, h ? 204 : 404);
    return true;
  }
  if (path === "/__mock/hosts" && method === "DELETE") {
    state.hosts = [];
    send(res, 204);
    return true;
  }
  if (!path.startsWith("/api/")) return false;

  if (path === "/api/auth/login" && method === "POST") {
    let key: string;
    try {
      key = String((JSON.parse((await readBody(req, 4096)).toString()) as { key?: unknown }).key ?? "");
    } catch {
      fail(res, 400, "bad_request", "send {\"key\": \"...\"}");
      return true;
    }
    if (key !== MOCK_KEY) fail(res, 401, "unauthorized", "unknown API key");
    else send(res, 200, { team: MOCK_TEAM }, { "set-cookie": `${COOKIE}=${MOCK_TEAM}; Path=/; HttpOnly; SameSite=Strict` });
    return true;
  }
  if (path === "/api/auth/logout" && method === "POST") {
    send(res, 204, undefined, { "set-cookie": `${COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0` });
    return true;
  }
  if (!authed(req)) {
    fail(res, 401, "unauthorized", "sign in, or send an API key as `Authorization: Bearer <key>`");
    return true;
  }

  const active = state.sessions.filter((s) => s.state === "running" || s.state === "finishing").length;
  if (path === "/api/me") send(res, 200, { team: MOCK_TEAM, activeSessions: active, maxSessions: 50, admin: true });
  else if (path === "/api/hosts" || path.startsWith("/api/hosts/")) await hosts(state, req, res, path, method);
  else if (path === "/api/pools") send(res, 200, state.pools);
  else if (path === "/api/apps" && method === "GET") send(res, 200, state.apps);
  else if (path === "/api/apps" && method === "POST") await uploadApp(state, req, res);
  else if (path === "/api/sessions") {
    const limit = Number(url.searchParams.get("limit") ?? 100);
    const want = url.searchParams.get("state");
    const list = state.sessions.filter((s) => !want || s.state === want);
    send(res, 200, list.slice(0, Number.isFinite(limit) ? limit : 100));
  } else {
    const m = /^\/api\/sessions\/([^/]+)(?:\/(live|artifacts)(?:\/(.+))?)?$/.exec(path);
    const s = m ? state.sessions.find((x) => x.id === decodeURIComponent(m[1]!)) : undefined;
    if (!m || !s) fail(res, 404, "not_found", "no such session");
    else if (m[2] === "live") {
      if (s.state !== "running") fail(res, 409, "not_running", "the session is not running");
      else streamMjpeg(req, res, s);
    } else if (m[2] === "artifacts" && m[3]) artifact(res, s, decodeURIComponent(m[3]));
    else if (!m[2] && method === "GET") send(res, 200, s);
    else if (!m[2] && method === "DELETE") {
      if (s.state === "running" || s.state === "queued") stopSession(state, s);
      send(res, 202);
    } else fail(res, 405, "method_not_allowed", "method not allowed");
  }
  return true;
}

/** Take control over WebSocket: say hello, then log what the client sends. */
export function attachControl(state: State, server: Server): void {
  const wss = new WebSocketServer({ noServer: true });
  server.on("upgrade", (req: IncomingMessage, socket: Duplex, head: Buffer) => {
    const m = /^\/api\/sessions\/([^/]+)\/control$/.exec(new URL(req.url ?? "/", "http://mock").pathname);
    if (!m) return; // Vite's own HMR socket, or something else
    const s = state.sessions.find((x) => x.id === decodeURIComponent(m[1]!));
    if (!authed(req) || !s || s.state !== "running") {
      socket.end("HTTP/1.1 403 Forbidden\r\n\r\n");
      return;
    }
    wss.handleUpgrade(req, socket, head, (ws) => {
      const screen = isDevice(s) ? DEVICE_SCREEN : BROWSER_SCREEN;
      ws.send(JSON.stringify({ type: "hello", kind: isDevice(s) ? "device" : "browser", ...screen }));
      ws.on("message", (data) => {
        try {
          state.controlLog.push({ session: s.id, ...(JSON.parse(String(data)) as object) });
        } catch {
          ws.close(1003, "send JSON");
        }
      });
    });
  });
}
