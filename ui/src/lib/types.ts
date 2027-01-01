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
  /** Admin teams may manage hosts. */
  admin?: boolean;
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
  /** Sessions announced with a heads-up that have not started, when there are any. */
  expected?: number;
  /** Seconds the oldest queued session has waited, when any are queued. */
  oldestWaitSecs?: number;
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
  /** A name the client gave the session, e.g. the test case. */
  name?: string;
  /** "off" when the client asked for no recording. */
  video?: "off" | null;
  createdMs: number;
  startedMs?: number | null;
  endedMs?: number | null;
  error?: string | null;
  artifacts: string[];
  artifactPrefix?: string;
  /** Why some of the session's files are missing. The session itself may be fine. */
  artifactError?: string | null;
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

export type HostSource = "farm" | "config";
export type HostStatus = "waiting" | "online" | "offline" | "draining" | "drained";
export type HostMode = "active" | "draining";

export interface PlanEntry {
  pool: string;
  count: number;
}

/** One line of a host's desired devices: an existing pool, or a new one described by what it runs. */
export type PlanLine =
  | { pool: string; count: number }
  | { platform: "ios"; deviceType: string; runtime: string; count: number; pool?: string }
  | { platform: "android"; avd: string; count: number; pool?: string };

export interface HostFacts {
  os: string;
  arch: string;
  cpus: number;
  memoryMb: number;
  agentVersion: string;
  xcode?: string;
  iosRuntimes: string[];
  iosDeviceTypes: string[];
  androidAvds: string[];
}

export interface HostDevice {
  id: string;
  pool: string;
  platform: string;
  deviceName: string;
  osVersion: string;
  /** ready, leased, booting, resetting, failed, draining, retiring, offline… */
  state: string;
  session?: string;
}

export interface Host {
  name: string;
  /** config = defined in Helm values: read-only here. */
  source: HostSource;
  status: HostStatus;
  mode: HostMode;
  plan: PlanEntry[];
  createdMs?: number;
  joinedMs?: number;
  /** Present while an unused join code is still valid. */
  joinExpiresMs?: number;
  lastSeenMs?: number;
  agentUrl?: string;
  /** false: the farm cannot call the agent back. */
  reachable?: boolean;
  reachError?: string;
  facts?: HostFacts;
  /** Most devices this host should run. */
  capacity?: number;
  devices: HostDevice[];
  busy: number;
}

export interface JoinCode {
  /** The host's name. */
  host: string;
  joinCode: string;
  expiresMs: number;
}
