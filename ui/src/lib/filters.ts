import type { Session, SessionState } from "./types";

export const STATES: readonly SessionState[] = ["queued", "running", "finishing", "done", "failed"];

export interface SessionFilter {
  state: SessionState | "all";
  engine: string | "all";
}

export const DEFAULT_FILTER: SessionFilter = { state: "all", engine: "all" };

const isState = (v: string | null): v is SessionState =>
  v !== null && (STATES as readonly string[]).includes(v);

/** Read the filter from the URL query (`?state=running&engine=firefox`). */
export function filterFromSearch(search: string): SessionFilter {
  const q = new URLSearchParams(search);
  const state = q.get("state");
  const engine = q.get("engine");
  return {
    state: isState(state) ? state : "all",
    engine: engine && engine.length > 0 ? engine : "all",
  };
}

/** The query string for a filter, without defaults; "" when nothing is set. */
export function filterToSearch(f: SessionFilter): string {
  const q = new URLSearchParams();
  if (f.state !== "all") q.set("state", f.state);
  if (f.engine !== "all") q.set("engine", f.engine);
  const s = q.toString();
  return s ? `?${s}` : "";
}

export function applyFilter(sessions: readonly Session[], f: SessionFilter): Session[] {
  return sessions.filter(
    (s) => (f.state === "all" || s.state === f.state) && (f.engine === "all" || s.engine === f.engine),
  );
}

/** Sort: live work first (running, finishing, queued), then newest first. */
const RANK: Record<SessionState, number> = { running: 0, finishing: 1, queued: 2, failed: 3, done: 3 };

export function sortSessions(sessions: readonly Session[]): Session[] {
  return [...sessions].sort((a, b) => RANK[a.state] - RANK[b.state] || b.createdMs - a.createdMs);
}

export function countByState(sessions: readonly Session[]): Record<SessionState, number> {
  const out: Record<SessionState, number> = { queued: 0, running: 0, finishing: 0, done: 0, failed: 0 };
  for (const s of sessions) out[s.state] += 1;
  return out;
}

/** Engines and platforms that appear in the list, in a stable order. */
export function enginesIn(sessions: readonly Session[]): string[] {
  const order = ["chromium", "firefox", "webkit", "android", "ios"];
  const seen = new Set(sessions.map((s) => s.engine as string));
  return [...seen].sort((a, b) => {
    const ia = order.indexOf(a);
    const ib = order.indexOf(b);
    return (ia === -1 ? 99 : ia) - (ib === -1 ? 99 : ib) || a.localeCompare(b);
  });
}
