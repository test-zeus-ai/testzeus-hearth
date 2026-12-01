import { useEffect, useRef, type ClipboardEvent, type KeyboardEvent, type PointerEvent } from "react";
import {
  browserKeyMessage,
  deviceKeyText,
  gestureToMessage,
  mouseButton,
  MOVE_INTERVAL_MS,
  normalisePoint,
  throttle,
  type ControlMessage,
  type GestureStart,
  type Point,
  type Size,
  type Throttled,
} from "../../lib/control";

interface Props {
  kind: "browser" | "device";
  natural?: Size;
  send: (m: ControlMessage) => void;
  onRelease: () => void;
}

/**
 * A focusable layer over the live image that turns pointer and keyboard input into control
 * messages. Browsers get mouse and key events; devices get taps, swipes and text.
 */
export function ControlSurface({ kind, natural, send, onRelease }: Props) {
  const el = useRef<HTMLDivElement>(null);
  const gesture = useRef<GestureStart | null>(null);
  const sendRef = useRef(send);
  useEffect(() => {
    sendRef.current = send;
  });

  const moveRef = useRef<Throttled<Point> | null>(null);
  useEffect(() => {
    const t = throttle<Point>(
      (p) => sendRef.current({ type: "mouse", action: "move", x: p.x, y: p.y, button: "left" }),
      MOVE_INTERVAL_MS,
    );
    moveRef.current = t;
    return () => t.cancel();
  }, []);
  const flushMove = () => moveRef.current?.flush();

  const point = (clientX: number, clientY: number, clamp = false): Point | null => {
    const node = el.current;
    if (!node) return null;
    return normalisePoint(clientX, clientY, node.getBoundingClientRect(), natural, clamp);
  };

  // Wheel needs a non-passive listener to keep the page from scrolling.
  useEffect(() => {
    const node = el.current;
    if (!node || kind !== "browser") return;
    const onWheel = (e: WheelEvent) => {
      const p = normalisePoint(e.clientX, e.clientY, node.getBoundingClientRect(), natural);
      if (!p) return;
      e.preventDefault();
      moveRef.current?.flush();
      sendRef.current({ type: "mouse", action: "wheel", x: p.x, y: p.y, button: "left", deltaY: Math.round(e.deltaY) });
    };
    node.addEventListener("wheel", onWheel, { passive: false });
    return () => node.removeEventListener("wheel", onWheel);
  }, [kind, natural]);

  useEffect(() => {
    el.current?.focus();
  }, []);

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    const p = point(e.clientX, e.clientY);
    if (!p) return;
    e.preventDefault();
    el.current?.focus();
    e.currentTarget.setPointerCapture?.(e.pointerId);
    if (kind === "device") {
      gesture.current = { point: p, clientX: e.clientX, clientY: e.clientY, timeMs: e.timeStamp };
      return;
    }
    flushMove();
    send({ type: "mouse", action: "down", x: p.x, y: p.y, button: mouseButton(e.button) });
  };

  const onPointerMove = (e: PointerEvent<HTMLDivElement>) => {
    if (kind === "device") return;
    const p = point(e.clientX, e.clientY);
    if (p) moveRef.current?.(p);
  };

  const onPointerUp = (e: PointerEvent<HTMLDivElement>) => {
    const p = point(e.clientX, e.clientY, true);
    if (!p) return;
    if (kind === "device") {
      const start = gesture.current;
      gesture.current = null;
      if (start) send(gestureToMessage(start, { point: p, clientX: e.clientX, clientY: e.clientY, timeMs: e.timeStamp }));
      return;
    }
    flushMove();
    send({ type: "mouse", action: "up", x: p.x, y: p.y, button: mouseButton(e.button) });
  };

  const onKey = (action: "down" | "up") => (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape") {
      if (action === "down") onRelease();
      return;
    }
    if ((e.metaKey || e.ctrlKey) && (e.key === "v" || e.key === "V")) return; // the paste event sends it
    e.preventDefault();
    if (kind === "browser") {
      const m = browserKeyMessage(action, e.key, { ctrl: e.ctrlKey, alt: e.altKey, meta: e.metaKey });
      if (m) send(m);
    } else if (action === "down") {
      const text = deviceKeyText(e.key);
      if (text) send({ type: "text", text });
    }
  };

  const onPaste = (e: ClipboardEvent<HTMLDivElement>) => {
    const text = e.clipboardData.getData("text");
    if (!text) return;
    e.preventDefault();
    send({ type: "text", text });
  };

  return (
    <div
      ref={el}
      className="control-surface"
      role="application"
      aria-label={`Remote ${kind}. Input goes to the session. Press Escape to release control.`}
      tabIndex={0}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={() => {
        gesture.current = null;
      }}
      onContextMenu={(e) => e.preventDefault()}
      onKeyDown={onKey("down")}
      onKeyUp={onKey("up")}
      onPaste={onPaste}
    />
  );
}
