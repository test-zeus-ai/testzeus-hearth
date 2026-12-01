import { useState, type ReactNode } from "react";
import { EngineMark } from "../../components/EngineMark";
import { EmptyState, Notice, StateBadge } from "../../components/bits";
import { api, ApiError } from "../../lib/api";
import { useAuth } from "../../lib/auth";
import {
  engineLabel,
  formatClock,
  formatDuration,
  isDeviceEngine,
  protocolLabel,
  sessionDuration,
  sessionSettled,
} from "../../lib/format";
import { useNow, usePoll } from "../../lib/hooks";
import { Link } from "../../lib/router";
import type { Session } from "../../lib/types";
import { LiveView } from "./LiveView";
import { Artifacts, Replay } from "./Replay";


function Meta({ session, now }: { session: Session; now: number }) {
  const dur = sessionDuration(session, now);
  const rows: [string, ReactNode][] = [
    ["Session", <code key="id">{session.id}</code>],
    ["Name", session.name ?? "—"],
    ["Team", session.team],
    ["Pool", <code key="pool">{session.pool}</code>],
    ["Protocol", protocolLabel(session.protocol)],
    ["Client", session.client ?? "—"],
    ["Pod / device", session.pod ? <code key="pod">{session.pod}</code> : "—"],
    ["Created", formatClock(session.createdMs)],
    ["Started", session.startedMs ? formatClock(session.startedMs) : "Not yet"],
    ["Ended", session.endedMs ? formatClock(session.endedMs) : "—"],
    ["Duration", dur === undefined ? "—" : formatDuration(dur)],
  ];
  if (session.artifactPrefix) rows.push(["Stored at", <code key="prefix">{session.artifactPrefix}</code>]);
  return (
    <section aria-labelledby="meta-heading">
      <h2 id="meta-heading" className="section-title">
        Details
      </h2>
      <dl className="meta">
        {rows.map(([k, v]) => (
          <div key={k} className="meta__row">
            <dt>{k}</dt>
            <dd>{v}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

function StopButton({ id, onStopped }: { id: string; onStopped: () => void }) {
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stop = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.stopSession(id);
      setConfirming(false);
      onStopped();
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Could not stop the session.");
    } finally {
      setBusy(false);
    }
  };
  if (!confirming) {
    return (
      <button type="button" className="button button--danger" onClick={() => setConfirming(true)}>
        Stop session
      </button>
    );
  }
  return (
    <div className="confirm" role="group" aria-label="Confirm stop">
      <span>Stop it now? The client is disconnected.</span>
      <button type="button" className="button button--danger" onClick={() => void stop()} disabled={busy}>
        {busy ? "Stopping…" : "Yes, stop"}
      </button>
      <button type="button" className="button button--quiet" onClick={() => setConfirming(false)} disabled={busy}>
        Keep running
      </button>
      {error ? <Notice>{error}</Notice> : null}
    </div>
  );
}

export function SessionDetailPage({ id }: { id: string }) {
  const { expired } = useAuth();
  const [settled, setSettled] = useState(false);
  // Poll while the session can still change, and for a short while after it ends (artifacts such
  // as a device log arrive after the video); then leave it.
  const q = usePoll(
    async () => {
      const got = await api.session(id);
      setSettled(sessionSettled(got, Date.now()));
      return got;
    },
    settled ? 0 : 2000,
    `session:${id}`,
    expired,
  );
  const now = useNow(1000);
  const s = q.data;

  if (q.error?.status === 404) {
    return (
      <EmptyState title="No such session">
        <p>
          It may belong to another team, or the id is wrong. <Link to="/">Back to sessions</Link>
        </p>
      </EmptyState>
    );
  }

  return (
    <div className="detail">
      <nav className="crumbs" aria-label="Breadcrumb">
        <Link to="/">Sessions</Link> <span aria-hidden="true">/</span> <span className="mono">{id}</span>
      </nav>
      {q.error && q.error.status !== 401 ? <Notice>{q.error.message}</Notice> : null}
      {!s ? (
        <p className="loading" role="status">
          Finding the session…
        </p>
      ) : (
        <>
          <header className="detail__head">
            <div className="detail__title">
              <EngineMark engine={s.engine} />
              <h1>{engineLabel(s.engine)} session</h1>
              <StateBadge state={s.state} />
            </div>
            {s.state === "running" || s.state === "queued" ? <StopButton id={s.id} onStopped={q.refresh} /> : null}
          </header>
          {s.error ? (
            <Notice>
              <strong>Error:</strong> {s.error}
            </Notice>
          ) : null}
          <div className="detail__grid">
            <div className="detail__main">
              {s.state === "running" ? (
                <LiveView sessionId={s.id} device={isDeviceEngine(s.engine)} />
              ) : s.state === "queued" ? (
                <div className="waiting">
                  <p className="waiting__title">Waiting for a free {isDeviceEngine(s.engine) ? "device" : "browser"}…</p>
                  <p className="faint">The live view starts as soon as the session does.</p>
                </div>
              ) : (
                <Replay session={s} />
              )}
            </div>
            <aside className="detail__side">
              <Meta session={s} now={now} />
              <Artifacts session={s} />
            </aside>
          </div>
        </>
      )}
    </div>
  );
}
