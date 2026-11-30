import { useEffect, useRef, useState, type ReactNode } from "react";
import { capacity, stateLabel } from "../lib/format";
import { copyText } from "../lib/hooks";
import type { Pool, SessionState } from "../lib/types";
import { Ember } from "./Ember";

export function StateBadge({ state }: { state: SessionState }) {
  return (
    <span className={`state state--${state}`}>
      <span className="state__dot" aria-hidden="true" />
      {stateLabel(state)}
    </span>
  );
}

export function CopyButton({ text, label = "Copy", className = "" }: { text: string; label?: string; className?: string }) {
  const [done, setDone] = useState<"idle" | "ok" | "fail">("idle");
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  const onClick = async () => {
    const ok = await copyText(text);
    setDone(ok ? "ok" : "fail");
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setDone("idle"), 1800);
  };

  return (
    <button type="button" className={`button button--small ${className}`} onClick={() => void onClick()}>
      <span aria-live="polite">{done === "ok" ? "Copied" : done === "fail" ? "Copy failed" : label}</span>
    </button>
  );
}

export function Notice({ tone = "fail", children }: { tone?: "fail" | "info"; children: ReactNode }) {
  return (
    <div className={`notice notice--${tone}`} role={tone === "fail" ? "alert" : "status"}>
      {children}
    </div>
  );
}

export function EmptyState({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="empty">
      <Ember size={72} sleeping />
      <h2 className="empty__title">{title}</h2>
      {children ? <div className="empty__body">{children}</div> : null}
    </div>
  );
}

export function PageHeader({ title, kicker, children }: { title: string; kicker?: ReactNode; children?: ReactNode }) {
  return (
    <div className="page-header">
      <div>
        {kicker ? <p className="page-header__kicker">{kicker}</p> : null}
        <h1 className="page-header__title">{title}</h1>
      </div>
      {children ? <div className="page-header__aside">{children}</div> : null}
    </div>
  );
}

/** One bar per pool: busy (ember), ready (wood), queued (hatched, past the bar if it overflows). */
export function CapacityBar({ pool }: { pool: Pool }) {
  const c = capacity(pool);
  const pct = (v: number) => `${(v * 100).toFixed(2)}%`;
  const label = `${c.busy} busy, ${c.ready} ready, ${c.queued} queued, of ${c.max} at most`;
  return (
    <div className="capacity">
      <div className="capacity__bar" role="img" aria-label={label}>
        <span className="capacity__busy" style={{ width: pct(c.busyShare) }} />
        <span className="capacity__ready" style={{ width: pct(c.readyShare) }} />
        <span className="capacity__queued" style={{ width: pct(c.queuedShare) }} />
      </div>
      <dl className="capacity__legend">
        <div>
          <dt>
            <span className="swatch swatch--busy" aria-hidden="true" />
            Busy
          </dt>
          <dd>{c.busy}</dd>
        </div>
        <div>
          <dt>
            <span className="swatch swatch--ready" aria-hidden="true" />
            Ready
          </dt>
          <dd>{c.ready}</dd>
        </div>
        <div>
          <dt>
            <span className="swatch swatch--queued" aria-hidden="true" />
            Queued
          </dt>
          <dd>{c.queued}</dd>
        </div>
        <div>
          <dt>Max</dt>
          <dd>{c.max}</dd>
        </div>
      </dl>
    </div>
  );
}
