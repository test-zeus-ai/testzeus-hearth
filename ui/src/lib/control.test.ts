import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  browserKeyMessage,
  contentBox,
  deviceKeyText,
  gestureToMessage,
  mouseButton,
  MIN_SWIPE_MS,
  normalisePoint,
  parseHello,
  throttle,
} from "./control";

const rect = { left: 100, top: 50, width: 400, height: 200 };

describe("normalisePoint", () => {
  it("maps client coordinates to 0..1 over the element", () => {
    expect(normalisePoint(100, 50, rect)).toEqual({ x: 0, y: 0 });
    expect(normalisePoint(300, 150, rect)).toEqual({ x: 0.5, y: 0.5 });
    expect(normalisePoint(500, 250, rect)).toEqual({ x: 1, y: 1 });
  });

  it("ignores points outside unless clamping", () => {
    expect(normalisePoint(50, 60, rect)).toBeNull();
    expect(normalisePoint(50, 300, rect, undefined, true)).toEqual({ x: 0, y: 1 });
  });

  it("accounts for letterboxing of a contained picture", () => {
    // A portrait 100x200 picture in a 400x200 box fills 100px in the middle.
    const natural = { width: 100, height: 200 };
    expect(contentBox(rect, natural)).toEqual({ left: 250, top: 50, width: 100, height: 200 });
    expect(normalisePoint(200, 100, rect, natural)).toBeNull();
    expect(normalisePoint(275, 100, rect, natural)).toEqual({ x: 0.25, y: 0.25 });
  });

  it("rounds to four decimals", () => {
    const p = normalisePoint(100 + 400 / 3, 50, rect)!;
    expect(p.x).toBe(0.3333);
  });

  it("returns null for an empty box", () => {
    expect(normalisePoint(0, 0, { left: 0, top: 0, width: 0, height: 0 })).toBeNull();
  });
});

describe("mouseButton", () => {
  it("maps DOM button numbers", () => {
    expect([mouseButton(0), mouseButton(1), mouseButton(2), mouseButton(4)]).toEqual(["left", "middle", "right", "left"]);
  });
});

describe("throttle", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("sends the first value at once, then at most once per interval, keeping the last", () => {
    const sent: number[] = [];
    const t = throttle<number>((v) => sent.push(v), 33, () => Date.now());
    t(1);
    t(2);
    t(3);
    expect(sent).toEqual([1]);
    vi.advanceTimersByTime(33);
    expect(sent).toEqual([1, 3]);
    vi.advanceTimersByTime(100);
    expect(sent).toEqual([1, 3]);
  });

  it("limits a 1 s burst of 120 moves to about 30", () => {
    const sent: number[] = [];
    const t = throttle<number>((v) => sent.push(v), 33, () => Date.now());
    for (let i = 0; i < 120; i++) {
      t(i);
      vi.advanceTimersByTime(1000 / 120);
    }
    vi.advanceTimersByTime(50);
    expect(sent.length).toBeGreaterThanOrEqual(28);
    expect(sent.length).toBeLessThanOrEqual(32);
    expect(sent.at(-1)).toBe(119);
  });

  it("flush sends the pending value now; cancel drops it", () => {
    const sent: number[] = [];
    const t = throttle<number>((v) => sent.push(v), 33, () => Date.now());
    t(1);
    t(2);
    t.flush();
    expect(sent).toEqual([1, 2]);
    t(3);
    t.cancel();
    vi.advanceTimersByTime(100);
    expect(sent).toEqual([1, 2]);
  });
});

describe("gestureToMessage (device)", () => {
  const start = { point: { x: 0.5, y: 0.8 }, clientX: 200, clientY: 400, timeMs: 1000 };

  it("is a tap when the pointer barely moves", () => {
    const m = gestureToMessage(start, { point: { x: 0.51, y: 0.8 }, clientX: 203, clientY: 402, timeMs: 1600 });
    expect(m).toEqual({ type: "tap", x: 0.5, y: 0.8 });
  });

  it("is a swipe when it travels, with the gesture's duration", () => {
    const m = gestureToMessage(start, { point: { x: 0.5, y: 0.2 }, clientX: 200, clientY: 100, timeMs: 1250 });
    expect(m).toEqual({ type: "swipe", x1: 0.5, y1: 0.8, x2: 0.5, y2: 0.2, ms: 250 });
  });

  it("gives very fast flicks a minimum duration", () => {
    const m = gestureToMessage(start, { point: { x: 0.9, y: 0.8 }, clientX: 300, clientY: 400, timeMs: 1005 });
    expect(m).toMatchObject({ type: "swipe", ms: MIN_SWIPE_MS });
  });
});

describe("keys", () => {
  it("passes DOM keys to browsers but keeps Escape local", () => {
    expect(browserKeyMessage("down", "Enter")).toEqual({ type: "key", action: "down", key: "Enter" });
    expect(browserKeyMessage("down", "_")).toEqual({ type: "text", text: "_" });
    expect(browserKeyMessage("down", "A")).toEqual({ type: "text", text: "A" });
    expect(browserKeyMessage("up", "a")).toBeNull();
    expect(browserKeyMessage("down", "a", { ctrl: true })).toEqual({ type: "key", action: "down", key: "a" });
    expect(browserKeyMessage("up", "a", { ctrl: true })).toEqual({ type: "key", action: "up", key: "a" });
    expect(browserKeyMessage("down", "Escape")).toBeNull();
    expect(browserKeyMessage("down", "Dead")).toBeNull();
  });

  it("turns printable keys into device text", () => {
    expect(deviceKeyText("a")).toBe("a");
    expect(deviceKeyText("Enter")).toBe("\n");
    expect(deviceKeyText("Shift")).toBeNull();
  });
});

describe("parseHello", () => {
  it("accepts the server greeting", () => {
    expect(parseHello('{"type":"hello","kind":"device","width":300,"height":640}')).toEqual({
      type: "hello",
      kind: "device",
      width: 300,
      height: 640,
    });
  });
  it("rejects anything else", () => {
    expect(parseHello('{"type":"other"}')).toBeNull();
    expect(parseHello("not json")).toBeNull();
    expect(parseHello(new ArrayBuffer(2))).toBeNull();
  });
});
