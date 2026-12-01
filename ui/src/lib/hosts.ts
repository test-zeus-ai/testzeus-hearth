// Pure helpers for the Hosts pages: join command, names, status wording, the devices editor.
import { formatDuration, poolSubtitle } from "./format";
import type { Host, HostDevice, HostStatus, PlanEntry, PlanLine, Pool } from "./types";

/** Host names: 1–48 lowercase letters, digits and dashes. */
const NAME_RE = /^[a-z0-9-]{1,48}$/;

/** Why a host name is not allowed, or null when it is fine. */
export function hostNameProblem(name: string, taken: readonly string[] = []): string | null {
  if (name.length === 0) return "Give the Mac a name.";
  if (name.length > 48) return "Use 48 characters or fewer.";
  if (!NAME_RE.test(name)) return "Use lowercase letters, digits and dashes, like mac-mini-3.";
  if (taken.includes(name)) return `There is already a host called ${name}.`;
  return null;
}

/** The first free name in mac-1, mac-2, … */
export function nextHostName(taken: readonly string[], prefix = "mac-"): string {
  const used = new Set(taken);
  for (let i = 1; ; i += 1) {
    const name = `${prefix}${i}`;
    if (!used.has(name)) return name;
  }
}

/** The one line to paste in Terminal on the Mac. */
export function joinCommand(origin: string, joinCode: string): string {
  const o = origin.replace(/\/+$/, "");
  return `curl -fsSL ${o}/join.sh | sh -s -- ${o} ${joinCode}`;
}

/** True once the agent has used its join code and reported in. */
export function hasJoined(host: Pick<Host, "status" | "joinExpiresMs">): boolean {
  return host.status !== "waiting" && host.joinExpiresMs === undefined;
}

export type Tone = "wait" | "ok" | "fail" | "wood" | "quiet";

export interface StatusInfo {
  label: string;
  /** One short sentence: what it means and what to do. */
  detail: string;
  tone: Tone;
}

/** How to say a host's status to a person. */
export function hostStatusInfo(
  host: Pick<Host, "status" | "busy" | "joinExpiresMs">,
  nowMs: number = Date.now(),
): StatusInfo {
  const s: HostStatus = host.status;
  switch (s) {
    case "waiting":
      if (host.joinExpiresMs === undefined || host.joinExpiresMs <= nowMs) {
        return {
          label: "Join code expired",
          detail: "Make a new join command with Reconnect and run it on the Mac.",
          tone: "fail",
        };
      }
      return { label: "Waiting to join", detail: "Run the join command in Terminal on the Mac.", tone: "wait" };
    case "online":
      return { label: "Online", detail: "Running its devices and taking tests.", tone: "ok" };
    case "offline":
      return {
        label: "Offline",
        detail: "The Mac stopped checking in. Check it is on, awake and logged in.",
        tone: "fail",
      };
    case "draining":
      return {
        label: "Draining",
        detail: `No new tests. Waiting for ${plural(host.busy, "running test")} to finish.`,
        tone: "wood",
      };
    case "drained":
      return { label: "Drained — safe to switch off", detail: "Nothing is running on it. Resume to take tests again.", tone: "quiet" };
  }
}

/** The device rows of a host's plan in the editor. */
export type EditorRow =
  | { key: string; kind: "pool"; pool: string; count: number }
  | { key: string; kind: "ios"; deviceType: string; runtime: string; count: number }
  | { key: string; kind: "android"; avd: string; count: number };

export const MAX_PER_ROW = 99;

export function rowsFromPlan(plan: readonly PlanEntry[]): EditorRow[] {
  return plan.map((p) => ({ key: `pool:${p.pool}`, kind: "pool", pool: p.pool, count: p.count }));
}

const lineKey = (l: PlanLine): string =>
  "platform" in l
    ? l.platform === "ios"
      ? `ios\u0000${l.deviceType}\u0000${l.runtime}`
      : `android\u0000${l.avd}`
    : `pool\u0000${l.pool}`;

/**
 * What to send as the host's whole plan. Rows asking for the same thing are merged and
 * rows with no devices are dropped.
 */
export function planLines(rows: readonly EditorRow[]): PlanLine[] {
  const out = new Map<string, PlanLine>();
  for (const r of rows) {
    const count = clampCount(r.count);
    if (count <= 0) continue;
    const line: PlanLine =
      r.kind === "pool"
        ? { pool: r.pool, count }
        : r.kind === "ios"
          ? { platform: "ios", deviceType: r.deviceType, runtime: r.runtime, count }
          : { platform: "android", avd: r.avd, count };
    const k = lineKey(line);
    const prev = out.get(k);
    out.set(k, prev ? { ...prev, count: prev.count + count } : line);
  }
  return [...out.values()];
}

export function clampCount(n: number): number {
  if (!Number.isFinite(n)) return 0;
  return Math.min(MAX_PER_ROW, Math.max(0, Math.floor(n)));
}

export function planTotal(rows: readonly { count: number }[]): number {
  return rows.reduce((n, r) => n + clampCount(r.count), 0);
}

export interface Fit {
  ok: boolean;
  /** "5 of 6", or "5" when the capacity is unknown. */
  label: string;
  /** Why it cannot be saved, when it does not fit. */
  reason?: string;
}

/** Whether `total` devices fit a host that should run at most `capacity`. */
export function capacityFit(total: number, capacity: number | undefined): Fit {
  if (capacity === undefined) return { ok: true, label: plural(total, "device") };
  const label = `${total} of ${capacity}`;
  if (total <= capacity) return { ok: true, label };
  return {
    ok: false,
    label,
    reason: `${plural(total, "device")} is more than this Mac can run well. It has room for ${capacity}.`,
  };
}

function versionParts(s: string): number[] {
  return (s.match(/\d+/g) ?? []).map(Number);
}

function compareVersions(a: string, b: string): number {
  const pa = versionParts(a);
  const pb = versionParts(b);
  for (let i = 0; i < Math.max(pa.length, pb.length); i += 1) {
    const d = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (d !== 0) return d;
  }
  return 0;
}

/** The newest iOS runtime, e.g. "iOS 27.2" out of ["iOS 26.4", "iOS 27.2"]. */
export function defaultRuntime(runtimes: readonly string[]): string | undefined {
  const ios = runtimes.filter((r) => /^ios\b/i.test(r));
  const pool = ios.length > 0 ? ios : runtimes;
  return [...pool].sort((a, b) => compareVersions(b, a))[0];
}

const PLAIN_IPHONE = /^iPhone \d+$/;
const FANCY = /\b(Pro|Max|Plus|mini|Air|SE)\b/;

/** A sensible first pick: the newest plain iPhone, then any iPhone that is not Pro/Max, then anything. */
export function defaultDeviceType(types: readonly string[]): string | undefined {
  const plain = types.filter((t) => PLAIN_IPHONE.test(t)).sort((a, b) => compareVersions(b, a));
  if (plain[0]) return plain[0];
  const iphone = types.find((t) => t.startsWith("iPhone") && !FANCY.test(t));
  return iphone ?? types.find((t) => t.startsWith("iPhone")) ?? types[0];
}

/** What a pool row shows: the pool's device and OS when known, else its name. */
export function poolRowLabel(pool: string, pools: readonly Pool[]): string {
  const p = pools.find((x) => x.name === pool);
  if (!p) return pool;
  const sub = poolSubtitle(p);
  return sub || pool;
}

export function plural(n: number, word: string): string {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

function osLabel(d: Pick<HostDevice, "platform" | "osVersion">): string {
  const os = d.platform === "ios" ? "iOS" : d.platform === "android" ? "Android" : d.platform;
  return `${os} ${d.osVersion}`.trim();
}

/** "3 iPhone 17 · iOS 27.2, 1 iPad Air · iOS 18.4" from a host's devices, or its plan when it has none yet. */
export function devicesSummary(host: Pick<Host, "devices" | "plan" | "busy">, pools: readonly Pool[] = []): string {
  const groups = new Map<string, number>();
  if (host.devices.length > 0) {
    for (const d of host.devices) {
      const k = [d.deviceName, osLabel(d)].filter(Boolean).join(" · ");
      groups.set(k, (groups.get(k) ?? 0) + 1);
    }
  } else {
    for (const p of host.plan) {
      const k = poolRowLabel(p.pool, pools);
      groups.set(k, (groups.get(k) ?? 0) + p.count);
    }
  }
  if (groups.size === 0) return "No devices yet";
  const parts = [...groups.entries()].map(([k, n]) => `${n} ${k}`);
  const busy = host.busy > 0 ? `, ${host.busy} busy` : "";
  return `${parts.join(", ")}${busy}`;
}

export const planCount = (plan: readonly PlanEntry[]): number => plan.reduce((n, p) => n + p.count, 0);

/** "4 of 6", or "4 planned" when the capacity is not known yet. Hosts from the Helm values have
 * no plan here; their devices are counted instead. */
export function capacityUse(host: Pick<Host, "plan" | "capacity"> & Partial<Pick<Host, "source" | "devices">>): string {
  if (host.source === "config") return `${host.devices?.length ?? 0} devices`;
  const n = planCount(host.plan);
  return host.capacity === undefined ? `${n} planned` : `${n} of ${host.capacity}`;
}

/** A device pool whose tests have waited a minute or more with nothing free. */
export function isShortOfDevices(p: Pool): boolean {
  return p.kind === "device" && p.queued > 0 && p.ready === 0 && (p.oldestWaitSecs ?? 0) >= 60;
}

export function shortageText(p: Pool): string {
  return `Short of devices — tests are waiting ${formatDuration((p.oldestWaitSecs ?? 0) * 1000)}`;
}

/** "24 GiB" from megabytes. */
export function formatMemory(mb: number): string {
  if (!Number.isFinite(mb) || mb <= 0) return "—";
  const gib = mb / 1024;
  return `${gib >= 10 ? Math.round(gib) : Math.round(gib * 10) / 10} GiB`;
}

export type DeviceTone = "ok" | "ember" | "wait" | "fail" | "wood" | "quiet";

export function deviceTone(state: string): DeviceTone {
  switch (state) {
    case "ready":
      return "ok";
    case "leased":
      return "ember";
    case "booting":
    case "resetting":
    case "creating":
      return "wait";
    case "failed":
      return "fail";
    case "draining":
    case "retiring":
      return "wood";
    default:
      return "quiet";
  }
}

const DEVICE_STATE_LABELS: Record<string, string> = {
  ready: "Ready",
  leased: "In use",
  booting: "Starting",
  resetting: "Resetting",
  failed: "Failed",
  draining: "Finishing",
  retiring: "Retiring",
  offline: "Offline",
};

export const deviceStateLabel = (state: string): string =>
  DEVICE_STATE_LABELS[state] ?? state.charAt(0).toUpperCase() + state.slice(1);
