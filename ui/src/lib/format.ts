import type { Pool, Session, SessionProtocol, SessionState } from "./types";

const ENGINE_LABELS: Record<string, string> = {
  chromium: "Chromium",
  firefox: "Firefox",
  webkit: "WebKit",
  android: "Android",
  ios: "iOS",
};

const PROTOCOL_LABELS: Record<SessionProtocol | "webdriver", string> = {
  playwright: "Playwright",
  cdp: "CDP",
  webdriver: "WebDriver",
  appium: "Appium",
};

const STATE_LABELS: Record<SessionState, string> = {
  queued: "Queued",
  running: "Live",
  finishing: "Finishing",
  done: "Done",
  failed: "Failed",
};

export const engineLabel = (engine: string): string => ENGINE_LABELS[engine] ?? engine;
export const protocolLabel = (p: string): string =>
  PROTOCOL_LABELS[p as SessionProtocol] ?? p;
export const stateLabel = (s: SessionState): string => STATE_LABELS[s];

export const isDeviceEngine = (engine: string): boolean => engine === "android" || engine === "ios";

/** "4s", "2m 05s", "1h 03m". Negative or invalid input gives "0s". */
export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "0s";
  const total = Math.floor(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (h > 0) return `${h}h ${String(m).padStart(2, "0")}m`;
  if (m > 0) return `${m}m ${String(s).padStart(2, "0")}s`;
  return `${s}s`;
}

/**
 * How long a session has run (or ran). Sessions that never started (queued, or failed before a
 * browser was found) have no duration; the API sends `null` for them.
 */
export function sessionDuration(s: Session, nowMs: number): number | undefined {
  if (s.startedMs == null) return undefined;
  return (s.endedMs ?? nowMs) - s.startedMs;
}

/** "just now", "12s ago", "5m ago", "3h ago", "2d ago". */
export function formatRelative(thenMs: number, nowMs: number): string {
  const diff = Math.max(0, nowMs - thenMs);
  const s = Math.floor(diff / 1000);
  if (s < 5) return "just now";
  if (s < 60) return `${s}s ago`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ago`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h ago`;
  return `${Math.floor(h / 24)}d ago`;
}

export function formatClock(ms: number): string {
  return new Date(ms).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

/** 1536 → "1.5 KB". Uses 1024 steps. */
export function formatBytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  const digits = i === 0 || v >= 10 ? 0 : 1;
  return `${v.toFixed(digits)} ${units[i]}`;
}

/** "hearth:app:3f9c…a1b2" for tight spaces. */
export function shortHash(sha: string, keep = 6): string {
  return sha.length <= keep * 2 + 1 ? sha : `${sha.slice(0, keep)}…${sha.slice(-4)}`;
}

/** What a pool runs, e.g. "Chromium · Playwright 1.65" or "Pixel 8 · Android 15". */
export function poolSubtitle(p: Pool): string {
  if (p.kind === "device") {
    const os = `${engineLabel(p.platform ?? "")} ${p.osVersion ?? ""}`.trim();
    return [p.deviceName, os].filter(Boolean).join(" · ");
  }
  const proto =
    p.protocol === "playwright" && p.playwrightVersion
      ? `Playwright ${p.playwrightVersion}`
      : protocolLabel(p.protocol);
  return `${engineLabel(p.engine ?? "")} · ${proto}`;
}

export interface Capacity {
  busy: number;
  ready: number;
  queued: number;
  max: number;
  /** Shares of the bar, 0..1, each clamped so they never overflow together. */
  busyShare: number;
  readyShare: number;
  queuedShare: number;
}

export function capacity(p: Pool): Capacity {
  const max = Math.max(p.maxSessions, 1);
  const busyShare = Math.min(p.leased / max, 1);
  const readyShare = Math.min(p.ready / max, 1 - busyShare);
  const queuedShare = Math.min(p.queued / max, 1 - busyShare - readyShare);
  return {
    busy: p.leased,
    ready: p.ready,
    queued: p.queued,
    max: p.maxSessions,
    busyShare,
    readyShare,
    queuedShare,
  };
}

/** Mask all but the last four characters of a key. */
export function maskKey(key: string): string {
  if (key.length <= 4) return "•".repeat(key.length);
  return `${"•".repeat(Math.min(key.length - 4, 20))}${key.slice(-4)}`;
}

/** States in which a session can still change. */
const ACTIVE_STATES = new Set(["queued", "running", "finishing"]);
/** Artifacts can arrive a little after a session ends (a device log is fetched after the video). */
export const ARTIFACT_GRACE_MS = 30_000;

/** Whether a session is finished and its artifacts are all in, so its page can stop polling. */
export function sessionSettled(s: Session, nowMs: number): boolean {
  if (ACTIVE_STATES.has(s.state)) return false;
  return s.endedMs == null || nowMs - s.endedMs > ARTIFACT_GRACE_MS;
}
