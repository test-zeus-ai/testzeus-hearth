import { describe, expect, it } from "vitest";
import {
  capacity,
  engineLabel,
  formatBytes,
  formatDuration,
  formatRelative,
  maskKey,
  poolSubtitle,
  sessionDuration,
  sessionSettled,
  shortHash,
} from "./format";
import type { Pool, Session } from "./types";

const pool = (p: Partial<Pool>): Pool => ({
  name: "p",
  kind: "browser",
  engine: "chromium",
  protocol: "playwright",
  maxSessions: 10,
  ready: 0,
  leased: 0,
  queued: 0,
  ...p,
});

describe("formatDuration", () => {
  it.each([
    [0, "0s"],
    [4_900, "4s"],
    [125_000, "2m 05s"],
    [3_780_000, "1h 03m"],
    [-5, "0s"],
    [Number.NaN, "0s"],
  ])("%d ms → %s", (ms, want) => expect(formatDuration(ms)).toBe(want));
});

describe("formatRelative", () => {
  const now = 1_000_000_000;
  it.each([
    [now - 2_000, "just now"],
    [now - 12_000, "12s ago"],
    [now - 5 * 60_000, "5m ago"],
    [now - 3 * 3_600_000, "3h ago"],
    [now - 2 * 86_400_000, "2d ago"],
    [now + 60_000, "just now"],
  ])("%d → %s", (then, want) => expect(formatRelative(then, now)).toBe(want));
});

describe("formatBytes", () => {
  it.each([
    [0, "0 B"],
    [512, "512 B"],
    [1536, "1.5 KB"],
    [48_213_504, "46 MB"],
    [-1, "0 B"],
  ])("%d → %s", (n, want) => expect(formatBytes(n)).toBe(want));
});

describe("sessionDuration", () => {
  const base: Session = { id: "s", team: "t", pool: "p", engine: "chromium", protocol: "playwright", state: "running", createdMs: 0, artifacts: [] };
  it("is undefined until the session starts", () => expect(sessionDuration(base, 50)).toBeUndefined());
  it("is undefined for a session that failed before it started", () =>
    expect(sessionDuration({ ...base, startedMs: null, endedMs: 30 }, 50)).toBeUndefined());
  it("runs to now while live", () => expect(sessionDuration({ ...base, startedMs: 10 }, 50)).toBe(40));
  it("stops at the end", () => expect(sessionDuration({ ...base, startedMs: 10, endedMs: 30 }, 50)).toBe(20));
});

describe("labels", () => {
  it("names engines and platforms", () => {
    expect(engineLabel("webkit")).toBe("WebKit");
    expect(engineLabel("ios")).toBe("iOS");
    expect(engineLabel("other")).toBe("other");
  });
  it("describes pools", () => {
    expect(poolSubtitle(pool({ playwrightVersion: "1.65" }))).toBe("Chromium · Playwright 1.65");
    expect(poolSubtitle(pool({ engine: "firefox", protocol: "webdriver" }))).toBe("Firefox · WebDriver");
    expect(
      poolSubtitle(pool({ kind: "device", engine: undefined, platform: "android", protocol: "appium", deviceName: "Pixel 8", osVersion: "15" })),
    ).toBe("Pixel 8 · Android 15");
  });
  it("shortens hashes and masks keys", () => {
    expect(shortHash("0123456789abcdef0123")).toBe("012345…0123");
    expect(shortHash("abc")).toBe("abc");
    expect(maskKey("hk_secret_1234")).toBe("••••••••••1234");
    expect(maskKey("abc")).toBe("•••");
  });
});

describe("capacity", () => {
  it("splits the bar by busy, ready and queued", () => {
    const c = capacity(pool({ maxSessions: 10, leased: 5, ready: 2, queued: 1 }));
    expect([c.busyShare, c.readyShare, c.queuedShare]).toEqual([0.5, 0.2, 0.1]);
  });
  it("never overflows the bar", () => {
    const c = capacity(pool({ maxSessions: 10, leased: 9, ready: 3, queued: 5 }));
    expect(c.busyShare + c.readyShare + c.queuedShare).toBeCloseTo(1);
    expect(c.queuedShare).toBe(0);
  });
  it("survives a zero maximum", () => {
    expect(capacity(pool({ maxSessions: 0, leased: 1 })).busyShare).toBe(1);
  });
});

describe("sessionSettled", () => {
  const s = { id: "x", team: "t", pool: "p", protocol: "playwright", artifacts: [], createdMs: 0 } as unknown as Session;
  it("keeps polling a running session", () => expect(sessionSettled({ ...s, state: "running" }, 100)).toBe(false));
  it("keeps polling just after the end, for late artifacts", () =>
    expect(sessionSettled({ ...s, state: "done", endedMs: 1_000 }, 5_000)).toBe(false));
  it("stops once the grace period is over", () =>
    expect(sessionSettled({ ...s, state: "done", endedMs: 1_000 }, 40_000)).toBe(true));
});
