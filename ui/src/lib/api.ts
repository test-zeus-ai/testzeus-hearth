import type { ApiErrorBody, App, Host, JoinCode, Me, PlanLine, Pool, Session, SessionState } from "./types";

/** An error answered by the gateway, or a network failure (status 0). */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

function isErrorBody(v: unknown): v is ApiErrorBody {
  if (typeof v !== "object" || v === null || !("error" in v)) return false;
  const e = (v as { error: unknown }).error;
  return typeof e === "object" && e !== null && "message" in e;
}

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
  let res: Response;
  try {
    res = await fetch(path, { credentials: "same-origin", ...init });
  } catch {
    throw new ApiError(0, "network", "Cannot reach the farm. Check your connection.");
  }
  const text = await res.text();
  let body: unknown = undefined;
  if (text) {
    try {
      body = JSON.parse(text);
    } catch {
      body = undefined;
    }
  }
  if (!res.ok) {
    if (isErrorBody(body)) throw new ApiError(res.status, body.error.code, body.error.message);
    throw new ApiError(res.status, "http", `Request failed (${res.status}).`);
  }
  return body as T;
}

const json = (value: unknown, method = "POST"): RequestInit => ({
  method,
  headers: { "content-type": "application/json" },
  body: JSON.stringify(value),
});

export interface SessionQuery {
  limit?: number;
  state?: SessionState;
}

export const api = {
  login: (key: string) => request<{ team: string }>("/api/auth/login", json({ key })),
  logout: () => request<void>("/api/auth/logout", { method: "POST" }),
  me: () => request<Me>("/api/me"),
  pools: () => request<Pool[]>("/api/pools"),
  sessions: (q: SessionQuery = {}) => {
    const params = new URLSearchParams({ limit: String(q.limit ?? 100) });
    if (q.state) params.set("state", q.state);
    return request<Session[]>(`/api/sessions?${params.toString()}`);
  },
  session: (id: string) => request<Session>(`/api/sessions/${encodeURIComponent(id)}`),
  stopSession: (id: string) =>
    request<void>(`/api/sessions/${encodeURIComponent(id)}`, { method: "DELETE" }),
  apps: () => request<App[]>("/api/apps"),
  uploadApp: (file: File) =>
    request<App>("/api/apps", {
      method: "POST",
      headers: { "content-type": "application/octet-stream", "x-filename": file.name },
      body: file,
    }),
  hosts: () => request<Host[]>("/api/hosts"),
  host: (name: string) => request<Host>(hostPath(name)),
  addHost: (name: string, like?: string) => request<JoinCode>("/api/hosts", json(like ? { name, like } : { name })),
  joinCode: (name: string) => request<JoinCode>(`${hostPath(name)}/join-code`, { method: "POST" }),
  setPlan: (name: string, devices: PlanLine[]) => request<Host>(`${hostPath(name)}/plan`, json({ devices }, "PUT")),
  drainHost: (name: string) => request<Host>(`${hostPath(name)}/drain`, { method: "POST" }),
  resumeHost: (name: string) => request<Host>(`${hostPath(name)}/resume`, { method: "POST" }),
  removeHost: (name: string) =>
    request<{ removed: boolean; stoppedSessions: number }>(hostPath(name), { method: "DELETE" }),
};

function hostPath(name: string): string {
  return `/api/hosts/${encodeURIComponent(name)}`;
}

export const liveUrl = (id: string) => `/api/sessions/${encodeURIComponent(id)}/live`;

export const artifactUrl = (id: string, name: string) =>
  `/api/sessions/${encodeURIComponent(id)}/artifacts/${name
    .split("/")
    .map(encodeURIComponent)
    .join("/")}`;

/** WebSocket URL for take-control, on the same origin as the page. */
export function controlUrl(id: string, loc: Pick<Location, "protocol" | "host"> = location): string {
  const scheme = loc.protocol === "https:" ? "wss:" : "ws:";
  return `${scheme}//${loc.host}/api/sessions/${encodeURIComponent(id)}/control`;
}
