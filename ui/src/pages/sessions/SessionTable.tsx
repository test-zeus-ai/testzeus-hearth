import { EngineMark } from "../../components/EngineMark";
import { StateBadge } from "../../components/bits";
import { liveUrl } from "../../lib/api";
import {
  engineLabel,
  formatClock,
  formatDuration,
  formatRelative,
  protocolLabel,
  sessionDuration,
} from "../../lib/format";
import { Link } from "../../lib/router";
import type { Session } from "../../lib/types";

/**
 * Browsers allow about six open connections per host over HTTP/1.1 and every MJPEG thumbnail
 * holds one, so only the first few live sessions get a moving thumbnail.
 */
export const MAX_LIVE_THUMBS = 3;

function Thumb({ session, live }: { session: Session; live: boolean }) {
  if (session.state !== "running") return <span className="thumb thumb--empty" aria-hidden="true" />;
  if (!live) return <span className="thumb thumb--glow" aria-hidden="true" />;
  return (
    <span className="thumb">
      <img src={liveUrl(session.id)} alt="" loading="lazy" decoding="async" width={80} height={50} />
    </span>
  );
}

export function SessionTable({ sessions, now }: { sessions: Session[]; now: number }) {
  const thumbIds = new Set(
    sessions
      .filter((s) => s.state === "running")
      .slice(0, MAX_LIVE_THUMBS)
      .map((s) => s.id),
  );
  return (
    <div className="table-wrap">
      <table className="sessions">
        <caption className="visually-hidden">Sessions, live first then newest</caption>
        <thead>
          <tr>
            <th scope="col">State</th>
            <th scope="col">Engine / platform</th>
            <th scope="col">Protocol</th>
            <th scope="col">Pool</th>
            <th scope="col">Name / client</th>
            <th scope="col">Started</th>
            <th scope="col" className="num">
              Duration
            </th>
            <th scope="col" className="num">
              Artifacts
            </th>
          </tr>
        </thead>
        <tbody>
          {sessions.map((s) => {
            const live = thumbIds.has(s.id);
            const dur = sessionDuration(s, now);
            const started = s.startedMs ?? s.createdMs;
            return (
              <tr key={s.id} className={`row row--${s.state}`}>
                <td data-label="State" className="cell-state">
                  <Thumb session={s} live={live} />
                  <StateBadge state={s.state} />
                </td>
                <td data-label="Engine" className="cell-engine">
                  <Link to={`/sessions/${encodeURIComponent(s.id)}`} className="row-link">
                    <EngineMark engine={s.engine} />
                    <span>{engineLabel(s.engine)}</span>
                    <span className="visually-hidden">, session {s.id}</span>
                  </Link>
                </td>
                <td data-label="Protocol">{protocolLabel(s.protocol)}</td>
                <td data-label="Pool" className="mono">
                  {s.pool}
                </td>
                <td
                  data-label="Name / client"
                  className="cell-client"
                  title={[s.name, s.client].filter(Boolean).join(" · ") || undefined}
                >
                  {s.name ? <span className="cell-name">{s.name}</span> : null}
                  {s.client ? (
                    <span className="cell-client-ua">{s.client}</span>
                  ) : s.name ? null : (
                    <span className="faint">—</span>
                  )}
                </td>
                <td data-label="Started">
                  <time dateTime={new Date(started).toISOString()} title={formatClock(started)}>
                    {formatRelative(started, now)}
                  </time>
                </td>
                <td data-label="Duration" className="num">
                  {dur === undefined ? <span className="faint">waiting</span> : formatDuration(dur)}
                </td>
                <td data-label="Artifacts" className="num">
                  {s.artifacts.length > 0 ? s.artifacts.length : <span className="faint">—</span>}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
