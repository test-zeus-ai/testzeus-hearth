// Hosts in the mock gateway: add a Mac, join it, choose its devices, drain, remove.
import { randomBytes } from "node:crypto";
import type { Host, HostDevice, HostFacts, PlanEntry, PlanLine, Pool } from "../src/lib/types";

/** How long after a join code is made the mock pretends the Mac ran it. */
export const AUTO_JOIN_MS = 8000;
const HOUR = 3_600_000;

export interface MockHost {
  name: string;
  source: "farm" | "config";
  mode: "active" | "draining";
  plan: PlanEntry[];
  createdMs: number;
  joinedMs?: number;
  joinExpiresMs?: number;
  /** When the mock agent "runs" the join command. */
  joinAtMs?: number;
  offline?: boolean;
  agentUrl?: string;
  reachError?: string;
  facts?: HostFacts;
  devices: HostDevice[];
}

export const MAC_FACTS: HostFacts = {
  os: "macOS 26.1",
  arch: "arm64",
  cpus: 12,
  memoryMb: 32768,
  agentVersion: "0.1.0",
  xcode: "26.1",
  iosRuntimes: ["iOS 18.4", "iOS 26.4", "iOS 27.2"],
  iosDeviceTypes: ["iPhone 16", "iPhone 17", "iPhone 17 Pro", "iPhone 17 Pro Max", "iPad Air 11-inch", "iPad Pro 13-inch"],
  androidAvds: [],
};

export function makeHosts(now = Date.now()): MockHost[] {
  const dev = (host: string, pool: string, i: number, name: string, os: string, state: string, session?: string): HostDevice => ({
    id: `${host}-${pool}-${i}`,
    pool,
    platform: "ios",
    deviceName: name,
    osVersion: os,
    state,
    session,
  });
  return [
    {
      name: "mac-1",
      source: "farm",
      mode: "active",
      plan: [
        { pool: "iphone-17-ios-27-2", count: 3 },
        { pool: "ipad-air-ios18", count: 1 },
      ],
      createdMs: now - 9 * 86_400_000,
      joinedMs: now - 9 * 86_400_000 + 300_000,
      agentUrl: "http://10.0.4.21:7070",
      facts: MAC_FACTS,
      devices: [
        dev("mac-1", "iphone-17-ios-27-2", 1, "iPhone 17", "27.2", "booting"),
        dev("mac-1", "iphone-17-ios-27-2", 2, "iPhone 17", "27.2", "resetting"),
        dev("mac-1", "iphone-17-ios-27-2", 3, "iPhone 17", "27.2", "failed"),
        dev("mac-1", "ipad-air-ios18", 1, "iPad Air 11-inch", "18.4", "leased", "s_1Vb6hJ33kL"),
      ],
    },
    {
      name: "mac-2",
      source: "farm",
      mode: "active",
      plan: [{ pool: "iphone-17-ios-27-2", count: 2 }],
      createdMs: now - 2 * 86_400_000,
      joinedMs: now - 2 * 86_400_000 + 120_000,
      agentUrl: "http://192.168.1.24:7070",
      reachError: "connection refused calling http://192.168.1.24:7070/health",
      facts: { ...MAC_FACTS, cpus: 8, memoryMb: 16384, iosRuntimes: ["iOS 27.2"] },
      devices: [
        dev("mac-2", "iphone-17-ios-27-2", 1, "iPhone 17", "27.2", "offline"),
        dev("mac-2", "iphone-17-ios-27-2", 2, "iPhone 17", "27.2", "offline"),
      ],
    },
    {
      name: "studio-ci",
      source: "config",
      mode: "active",
      plan: [{ pool: "ipad-air-ios18", count: 2 }],
      createdMs: now - 30 * 86_400_000,
      joinedMs: now - 30 * 86_400_000,
      agentUrl: "http://studio-ci.lan:7070",
      facts: { ...MAC_FACTS, cpus: 24, memoryMb: 65536, xcode: "26.0" },
      devices: [
        dev("studio-ci", "ipad-air-ios18", 1, "iPad Air 11-inch", "18.4", "ready"),
        dev("studio-ci", "ipad-air-ios18", 2, "iPad Air 11-inch", "18.4", "ready"),
      ],
    },
  ];
}

/** Two cores and 3 GiB per device, with 4 GiB kept for the OS. */
export function capacityOf(f: HostFacts): number {
  return Math.max(0, Math.min(Math.floor(f.cpus / 2), Math.floor((f.memoryMb - 4096) / 3072)));
}

/** Let time pass: a pending join completes, starting devices become ready. */
function tick(h: MockHost, now: number): void {
  if (h.joinAtMs !== undefined && h.joinAtMs <= now && (h.joinExpiresMs ?? 0) > now) {
    h.joinAtMs = undefined;
    h.joinExpiresMs = undefined;
    h.joinedMs = now;
    h.offline = false;
    h.reachError = undefined;
    h.agentUrl = h.agentUrl ?? `http://10.0.4.${30 + (h.name.length % 20)}:7070`;
    h.facts = h.facts ?? MAC_FACTS;
  }
}

export function viewHost(h: MockHost, now = Date.now()): Host {
  tick(h, now);
  const busy = h.devices.filter((d) => d.state === "leased").length;
  const status: Host["status"] =
    h.joinedMs === undefined
      ? "waiting"
      : h.offline
        ? "offline"
        : h.mode === "draining"
          ? busy > 0
            ? "draining"
            : "drained"
          : "online";
  return {
    name: h.name,
    source: h.source,
    status,
    mode: h.mode,
    plan: h.plan,
    createdMs: h.createdMs,
    joinedMs: h.joinedMs,
    joinExpiresMs: h.joinExpiresMs,
    lastSeenMs: h.joinedMs === undefined || h.offline ? h.joinedMs : now - 4000,
    agentUrl: h.agentUrl,
    reachable: h.joinedMs === undefined ? undefined : !h.reachError,
    reachError: h.reachError,
    facts: h.facts,
    capacity: h.facts ? capacityOf(h.facts) : undefined,
    devices: h.devices,
    busy,
  };
}

export const newJoinCode = (): string => `hj_${randomBytes(12).toString("hex")}`;

export function issueJoinCode(h: MockHost, now = Date.now()): { joinCode: string; expiresMs: number } {
  const expiresMs = now + HOUR;
  h.joinExpiresMs = expiresMs;
  h.joinAtMs = now + AUTO_JOIN_MS;
  return { joinCode: newJoinCode(), expiresMs };
}

const slug = (s: string) =>
  s
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");

export class PlanError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
}

/** Resolve plan lines to pools (creating new ones), check the fit, and replace the host's plan. */
export function applyPlan(h: MockHost, lines: PlanLine[], pools: Pool[]): { plan: PlanEntry[]; pools: Pool[] } {
  let nextPools = pools;
  const plan: PlanEntry[] = [];
  for (const l of lines) {
    const count = Number(l.count);
    if (!Number.isInteger(count) || count < 0) throw new PlanError("bad_plan", "count must be a whole number");
    let pool: string;
    if (!("platform" in l)) {
      if (!pools.some((p) => p.name === l.pool)) throw new PlanError("unknown_pool", `there is no pool called ${l.pool}`);
      pool = l.pool;
    } else if (l.platform === "ios") {
      if (!h.facts?.iosRuntimes.includes(l.runtime))
        throw new PlanError("runtime_missing", `${l.runtime} is not installed on ${h.name}. Install it in Xcode, then try again.`);
      if (!h.facts.iosDeviceTypes.includes(l.deviceType))
        throw new PlanError("device_type_missing", `${h.name} has no ${l.deviceType} simulator type.`);
      pool = l.pool ?? slug(`${l.deviceType} ${l.runtime}`);
      if (!nextPools.some((p) => p.name === pool)) {
        nextPools = [
          ...nextPools,
          {
            name: pool,
            kind: "device",
            platform: "ios",
            protocol: "appium",
            deviceName: l.deviceType,
            osVersion: l.runtime.replace(/^iOS\s*/i, ""),
            maxSessions: 0,
            ready: 0,
            leased: 0,
            queued: 0,
          },
        ];
      }
    } else {
      if (!h.facts?.androidAvds.includes(l.avd)) throw new PlanError("avd_missing", `${h.name} has no AVD called ${l.avd}.`);
      pool = l.pool ?? slug(l.avd);
    }
    const prev = plan.find((p) => p.pool === pool);
    if (prev) prev.count += count;
    else if (count > 0) plan.push({ pool, count });
  }
  const total = plan.reduce((n, p) => n + p.count, 0);
  const cap = h.facts ? capacityOf(h.facts) : 0;
  if (total > cap && h.facts) {
    const gib = Math.round(h.facts.memoryMb / 1024);
    throw new PlanError(
      "plan_does_not_fit",
      `${total} devices is more than this host can run well: ${h.facts.cpus} cores and ${gib} GiB leave room for ${cap}`,
    );
  }
  // Keep devices that still fit the plan, start the rest.
  const devices: HostDevice[] = [];
  for (const p of plan) {
    const info = nextPools.find((x) => x.name === p.pool);
    for (let i = 1; i <= p.count; i += 1) {
      const id = `${h.name}-${p.pool}-${i}`;
      devices.push(
        h.devices.find((d) => d.id === id) ?? {
          id,
          pool: p.pool,
          platform: info?.platform ?? "ios",
          deviceName: info?.deviceName ?? p.pool,
          osVersion: info?.osVersion ?? "",
          state: "booting",
        },
      );
    }
  }
  h.plan = plan;
  h.devices = devices;
  return { plan, pools: nextPools };
}
