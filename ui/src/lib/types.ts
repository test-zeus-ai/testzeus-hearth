// Shapes returned by the Hearth gateway under /api.

export type Engine = "chromium" | "firefox" | "webkit";
export type Platform = "android" | "ios";
export type PoolProtocol = "playwright" | "webdriver" | "appium";
export type SessionProtocol = "playwright" | "cdp" | "webdriver" | "appium";
export type SessionState = "queued" | "running" | "finishing" | "done" | "failed";

export interface Me {
  team: string;
  activeSessions: number;
  /** 0 means unlimited. */
  maxSessions: number;
}

export interface Pool {
  name: string;
  kind: "browser" | "device";
  engine?: Engine;
  platform?: Platform;
  protocol: PoolProtocol;
  playwrightVersion?: string;
  deviceName?: string;
  osVersion?: string;
  maxSessions: number;
  ready: number;
  leased: number;
  queued: number;
}

export interface Session {
  id: string;
  team: string;
  pool: string;
  /** Browser engine, or the platform (android / ios) for device sessions. */
  engine: Engine | Platform;
  protocol: SessionProtocol;
  state: SessionState;
  pod?: string;
  client?: string;
  createdMs: number;
  startedMs?: number;
  endedMs?: number;
  error?: string;
  artifacts: string[];
  artifactPrefix?: string;
}

export interface App {
  sha256: string;
  name: string;
  size: number;
  uploadedMs: number;
  ref: string;
}

export interface ApiErrorBody {
  error: { code: string; message: string };
}
