import { useCallback, useEffect, useRef, useState } from "react";
import { controlUrl } from "../../lib/api";
import { parseHello, type ControlMessage, type Hello } from "../../lib/control";

export type ControlStatus = "off" | "connecting" | "open" | "closed";

export interface Control {
  status: ControlStatus;
  hello: Hello | null;
  send: (m: ControlMessage) => void;
}

/** The take-control WebSocket. Opens while `enabled`; the server speaks first with `hello`. */
export function useControl(sessionId: string, enabled: boolean): Control {
  const [phase, setPhase] = useState<"connecting" | "open" | "closed">("connecting");
  const [hello, setHello] = useState<Hello | null>(null);
  const ws = useRef<WebSocket | null>(null);

  useEffect(() => {
    if (!enabled) return;
    const sock = new WebSocket(controlUrl(sessionId));
    ws.current = sock;
    sock.onmessage = (ev) => {
      const h = parseHello(ev.data);
      if (h) {
        setHello(h);
        setPhase("open");
      }
    };
    sock.onclose = () => {
      if (ws.current === sock) setPhase("closed");
    };
    return () => {
      ws.current = null;
      sock.onmessage = null;
      sock.onclose = null;
      sock.close();
      setPhase("connecting");
      setHello(null);
    };
  }, [sessionId, enabled]);

  const send = useCallback((m: ControlMessage) => {
    const sock = ws.current;
    if (sock && sock.readyState === WebSocket.OPEN) sock.send(JSON.stringify(m));
  }, []);

  return { status: enabled ? phase : "off", hello: enabled ? hello : null, send };
}
