// Turns pointer and keyboard input over the live image into take-control messages.
// Coordinates are normalised to 0..1 over the picture the stream shows.

export type MouseButton = "left" | "middle" | "right";

export type BrowserMessage =
  | { type: "mouse"; action: "move" | "down" | "up" | "wheel"; x: number; y: number; button: MouseButton; deltaY?: number }
  | { type: "key"; action: "down" | "up"; key: string }
  | { type: "text"; text: string };

export type DeviceMessage =
  | { type: "tap"; x: number; y: number }
  | { type: "swipe"; x1: number; y1: number; x2: number; y2: number; ms: number }
  | { type: "text"; text: string }
  | { type: "button"; name: "home" | "back" }
  | { type: "rotate"; to: "portrait" | "landscape" };

export type ControlMessage = BrowserMessage | DeviceMessage;

export interface Hello {
  type: "hello";
  kind: "browser" | "device";
  width: number;
  height: number;
}

export interface Point {
  x: number;
  y: number;
}

export interface Rect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface Size {
  width: number;
  height: number;
}

/** Mouse moves are sent at most this often (about 30 per second). */
export const MOVE_INTERVAL_MS = 33;

/** A pointer that travels less than this (in CSS pixels) is a tap, not a swipe. */
export const TAP_SLOP_PX = 8;

/** A press held longer than this with no travel is still a tap; held and moved is a swipe. */
export const MIN_SWIPE_MS = 50;

const clamp01 = (v: number) => Math.min(1, Math.max(0, v));
const round4 = (v: number) => Math.round(v * 10000) / 10000;

/**
 * The box the picture actually fills inside an element drawn with `object-fit: contain`.
 * Without a natural size the whole element is the picture.
 */
export function contentBox(rect: Rect, natural?: Size): Rect {
  if (!natural || natural.width <= 0 || natural.height <= 0 || rect.width <= 0 || rect.height <= 0) {
    return rect;
  }
  const scale = Math.min(rect.width / natural.width, rect.height / natural.height);
  const width = natural.width * scale;
  const height = natural.height * scale;
  return {
    left: rect.left + (rect.width - width) / 2,
    top: rect.top + (rect.height - height) / 2,
    width,
    height,
  };
}

/**
 * Client coordinates → 0..1 over the picture. Returns null when the point falls in the
 * letterbox around the picture, unless `clampOutside` is set (used to finish a drag that left it).
 */
export function normalisePoint(
  clientX: number,
  clientY: number,
  rect: Rect,
  natural?: Size,
  clampOutside = false,
): Point | null {
  const box = contentBox(rect, natural);
  if (box.width <= 0 || box.height <= 0) return null;
  const x = (clientX - box.left) / box.width;
  const y = (clientY - box.top) / box.height;
  const inside = x >= 0 && x <= 1 && y >= 0 && y <= 1;
  if (!inside && !clampOutside) return null;
  return { x: round4(clamp01(x)), y: round4(clamp01(y)) };
}

export function mouseButton(button: number): MouseButton {
  if (button === 1) return "middle";
  if (button === 2) return "right";
  return "left";
}

export interface Throttled<T> {
  (value: T): void;
  /** Send the pending value now, if any. */
  flush(): void;
  cancel(): void;
}

/**
 * Leading + trailing throttle: the first value goes out at once, later ones at most once per
 * interval, and the last value in a burst is always delivered.
 */
export function throttle<T>(fn: (value: T) => void, intervalMs: number, now: () => number = Date.now): Throttled<T> {
  let last = -Infinity;
  let pending: { value: T } | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;

  const fire = () => {
    timer = null;
    if (!pending) return;
    const { value } = pending;
    pending = null;
    last = now();
    fn(value);
  };

  const throttled = ((value: T) => {
    const wait = last + intervalMs - now();
    pending = { value };
    if (wait <= 0) {
      if (timer) clearTimeout(timer);
      fire();
    } else if (!timer) {
      timer = setTimeout(fire, wait);
    }
  }) as Throttled<T>;

  throttled.flush = () => {
    if (timer) clearTimeout(timer);
    fire();
  };
  throttled.cancel = () => {
    if (timer) clearTimeout(timer);
    timer = null;
    pending = null;
  };
  return throttled;
}

export interface GestureStart {
  point: Point;
  clientX: number;
  clientY: number;
  timeMs: number;
}

/** A finished device gesture: short travel is a tap where it started, anything else a swipe. */
export function gestureToMessage(
  start: GestureStart,
  end: { point: Point; clientX: number; clientY: number; timeMs: number },
): DeviceMessage {
  const travel = Math.hypot(end.clientX - start.clientX, end.clientY - start.clientY);
  if (travel < TAP_SLOP_PX) return { type: "tap", x: start.point.x, y: start.point.y };
  return {
    type: "swipe",
    x1: start.point.x,
    y1: start.point.y,
    x2: end.point.x,
    y2: end.point.y,
    ms: Math.max(MIN_SWIPE_MS, Math.round(end.timeMs - start.timeMs)),
  };
}

/** Keys that never go to the remote browser: they belong to this page. */
const LOCAL_KEYS = new Set(["Escape"]);

/**
 * The message for one key event on a remote browser. A printable character typed without Ctrl, Alt
 * or Meta goes as text (on key down only), so the browser gets exactly that character, `_`, `A` or
 * `é` alike. Named keys (Enter, arrows, Shift, ...) and shortcuts go as key presses.
 */
export function browserKeyMessage(
  action: "down" | "up",
  key: string,
  mods: { ctrl?: boolean; alt?: boolean; meta?: boolean } = {},
): BrowserMessage | null {
  if (LOCAL_KEYS.has(key) || key === "Unidentified" || key === "Dead") return null;
  if ([...key].length === 1 && !mods.ctrl && !mods.alt && !mods.meta) {
    return action === "down" ? { type: "text", text: key } : null;
  }
  return { type: "key", action, key };
}

/** Keys that become typed text on a device (devices have no key events in the protocol). */
export function deviceKeyText(key: string): string | null {
  if (key === "Enter") return "\n";
  if (key === "Tab") return "\t";
  return key.length === 1 ? key : null;
}

export function parseHello(data: unknown): Hello | null {
  if (typeof data !== "string") return null;
  try {
    const v = JSON.parse(data) as Partial<Hello>;
    if (v.type !== "hello" || (v.kind !== "browser" && v.kind !== "device")) return null;
    return { type: "hello", kind: v.kind, width: Number(v.width) || 0, height: Number(v.height) || 0 };
  } catch {
    return null;
  }
}
