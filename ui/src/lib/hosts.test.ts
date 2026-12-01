import { describe, expect, it } from "vitest";
import {
  capacityFit,
  capacityUse,
  defaultDeviceType,
  defaultRuntime,
  devicesSummary,
  formatMemory,
  hasJoined,
  hostNameProblem,
  hostStatusInfo,
  isShortOfDevices,
  joinCommand,
  nextHostName,
  planLines,
  planTotal,
  poolRowLabel,
  rowsFromPlan,
  shortageText,
  type EditorRow,
} from "./hosts";
import type { Host, Pool } from "./types";

const pool = (p: Partial<Pool>): Pool => ({
  name: "p",
  kind: "device",
  platform: "ios",
  protocol: "appium",
  maxSessions: 4,
  ready: 0,
  leased: 0,
  queued: 0,
  ...p,
});

const host = (h: Partial<Host>): Host => ({
  name: "mac-1",
  source: "farm",
  status: "online",
  mode: "active",
  plan: [],
  devices: [],
  busy: 0,
  ...h,
});

describe("joinCommand", () => {
  it("builds the one line to paste on the Mac", () => {
    expect(joinCommand("https://farm.example.org", "jc_abc")).toBe(
      "curl -fsSL https://farm.example.org/join.sh | sh -s -- https://farm.example.org jc_abc",
    );
  });
  it("drops a trailing slash from the origin", () => {
    expect(joinCommand("http://localhost:8080/", "x")).toBe(
      "curl -fsSL http://localhost:8080/join.sh | sh -s -- http://localhost:8080 x",
    );
  });
});

describe("nextHostName", () => {
  it.each([
    [[], "mac-1"],
    [["mac-1", "mac-2"], "mac-3"],
    [["mac-2", "studio"], "mac-1"],
    [["mac-1", "mac-3"], "mac-2"],
  ])("%j → %s", (taken, want) => expect(nextHostName(taken)).toBe(want));
});

describe("hostNameProblem", () => {
  it("accepts lowercase, digits and dashes", () => expect(hostNameProblem("mac-mini-3")).toBeNull());
  it.each(["", "Mac-1", "mac_1", "mac 1", "a".repeat(49)])("rejects %j", (n) =>
    expect(hostNameProblem(n)).not.toBeNull(),
  );
  it("rejects a taken name", () => expect(hostNameProblem("mac-1", ["mac-1"])).toMatch(/already/));
  it("accepts 48 characters", () => expect(hostNameProblem("a".repeat(48))).toBeNull());
});

describe("hostStatusInfo", () => {
  const now = 1_000_000;
  it("waiting with a valid code asks to run the command", () => {
    expect(hostStatusInfo(host({ status: "waiting", joinExpiresMs: now + 1000 }), now)).toMatchObject({
      label: "Waiting to join",
      tone: "wait",
    });
  });
  it("waiting with an expired code says so", () => {
    expect(hostStatusInfo(host({ status: "waiting", joinExpiresMs: now - 1 }), now).label).toBe("Join code expired");
  });
  it("drained is safe to switch off", () => {
    expect(hostStatusInfo(host({ status: "drained" }), now).label).toBe("Drained — safe to switch off");
  });
  it("draining counts the running tests", () => {
    expect(hostStatusInfo(host({ status: "draining", busy: 1 }), now).detail).toContain("1 running test ");
    expect(hostStatusInfo(host({ status: "draining", busy: 3 }), now).detail).toContain("3 running tests");
  });
  it.each([
    ["online", "ok"],
    ["offline", "fail"],
  ] as const)("%s has tone %s", (status, tone) => expect(hostStatusInfo(host({ status }), now).tone).toBe(tone));
});

describe("hasJoined", () => {
  it("is false while waiting or while the code is unused", () => {
    expect(hasJoined({ status: "waiting", joinExpiresMs: 5 })).toBe(false);
    expect(hasJoined({ status: "offline", joinExpiresMs: 5 })).toBe(false);
  });
  it("is true once the code is used and the host reports", () => {
    expect(hasJoined({ status: "online" })).toBe(true);
  });
});

describe("devices editor", () => {
  const rows: EditorRow[] = [
    { key: "a", kind: "pool", pool: "iphone-17-ios-27-2", count: 2 },
    { key: "b", kind: "ios", deviceType: "iPhone 17", runtime: "iOS 27.2", count: 1 },
    { key: "c", kind: "ios", deviceType: "iPhone 17", runtime: "iOS 27.2", count: 2 },
    { key: "d", kind: "android", avd: "Pixel_8_API_35", count: 1 },
    { key: "e", kind: "pool", pool: "empty", count: 0 },
  ];

  it("turns rows into plan lines, merging duplicates and dropping empty rows", () => {
    expect(planLines(rows)).toEqual([
      { pool: "iphone-17-ios-27-2", count: 2 },
      { platform: "ios", deviceType: "iPhone 17", runtime: "iOS 27.2", count: 3 },
      { platform: "android", avd: "Pixel_8_API_35", count: 1 },
    ]);
  });

  it("an empty editor sends an empty plan", () => expect(planLines([])).toEqual([]));

  it("starts from the server plan as pool rows", () => {
    expect(rowsFromPlan([{ pool: "x", count: 3 }])).toEqual([{ key: "pool:x", kind: "pool", pool: "x", count: 3 }]);
  });

  it("totals the rows", () => expect(planTotal(rows)).toBe(6));

  it("checks the total against capacity", () => {
    expect(capacityFit(5, 6)).toEqual({ ok: true, label: "5 of 6" });
    const over = capacityFit(7, 6);
    expect(over.ok).toBe(false);
    expect(over.label).toBe("7 of 6");
    expect(over.reason).toContain("room for 6");
    expect(capacityFit(3, undefined)).toEqual({ ok: true, label: "3 devices" });
  });
});

describe("pickers", () => {
  it("picks the newest iOS runtime", () => {
    expect(defaultRuntime(["iOS 26.4", "iOS 27.2", "iOS 27.10", "watchOS 12.0"])).toBe("iOS 27.10");
    expect(defaultRuntime([])).toBeUndefined();
  });
  it("prefers the newest plain iPhone", () => {
    expect(defaultDeviceType(["iPhone 17 Pro", "iPad Air 11-inch", "iPhone 16", "iPhone 17", "iPhone 17 Pro Max"])).toBe(
      "iPhone 17",
    );
    expect(defaultDeviceType(["iPad mini", "iPhone 17 Pro"])).toBe("iPhone 17 Pro");
    expect(defaultDeviceType(["iPad mini"])).toBe("iPad mini");
  });
  it("labels a pool row by what it runs", () => {
    const pools = [pool({ name: "iphone-17-ios-27-2", deviceName: "iPhone 17", osVersion: "27.2" })];
    expect(poolRowLabel("iphone-17-ios-27-2", pools)).toBe("iPhone 17 · iOS 27.2");
    expect(poolRowLabel("unknown", pools)).toBe("unknown");
  });
});

describe("summaries", () => {
  const dev = (state: string) => ({ id: state, pool: "p", platform: "ios", deviceName: "iPhone 17", osVersion: "27.2", state });
  it("groups devices and counts busy ones", () => {
    expect(devicesSummary(host({ devices: [dev("ready"), dev("leased"), dev("ready")], busy: 1 }))).toBe(
      "3 iPhone 17 · iOS 27.2, 1 busy",
    );
  });
  it("falls back to the plan before devices exist", () => {
    const pools = [pool({ name: "p", deviceName: "iPhone 17", osVersion: "27.2" })];
    expect(devicesSummary(host({ plan: [{ pool: "p", count: 2 }] }), pools)).toBe("2 iPhone 17 · iOS 27.2");
    expect(devicesSummary(host({}))).toBe("No devices yet");
  });
  it("shows capacity use", () => {
    expect(capacityUse(host({ plan: [{ pool: "a", count: 3 }, { pool: "b", count: 1 }], capacity: 6 }))).toBe("4 of 6");
    expect(capacityUse(host({ plan: [{ pool: "a", count: 2 }] }))).toBe("2 planned");
  });
  it("formats memory", () => {
    expect(formatMemory(24576)).toBe("24 GiB");
    expect(formatMemory(8192)).toBe("8 GiB");
    expect(formatMemory(0)).toBe("—");
  });
});

describe("short of devices", () => {
  it("flags device pools waiting a minute with nothing ready", () => {
    expect(isShortOfDevices(pool({ queued: 2, ready: 0, oldestWaitSecs: 95 }))).toBe(true);
    expect(isShortOfDevices(pool({ queued: 2, ready: 0, oldestWaitSecs: 30 }))).toBe(false);
    expect(isShortOfDevices(pool({ queued: 2, ready: 1, oldestWaitSecs: 95 }))).toBe(false);
    expect(isShortOfDevices(pool({ queued: 0, ready: 0, oldestWaitSecs: 95 }))).toBe(false);
    expect(isShortOfDevices(pool({ kind: "browser", queued: 2, ready: 0, oldestWaitSecs: 95 }))).toBe(false);
  });
  it("says how long tests have waited", () => {
    expect(shortageText(pool({ oldestWaitSecs: 95 }))).toBe("Short of devices — tests are waiting 1m 35s");
  });
});

describe("capacityUse for hosts from the Helm values", () => {
  it("counts their devices instead of a plan", () => {
    expect(capacityUse({ plan: [], source: "config", devices: [{} as never, {} as never] })).toBe("2 devices");
  });
});
