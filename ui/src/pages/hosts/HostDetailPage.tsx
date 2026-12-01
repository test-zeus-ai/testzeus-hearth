import { useState, type ReactNode } from "react";
import { EmptyState, Notice } from "../../components/bits";
import { api, ApiError } from "../../lib/api";
import { useAuth } from "../../lib/auth";
import { formatClock, formatRelative } from "../../lib/format";
import { useNow, usePoll } from "../../lib/hooks";
import { deviceStateLabel, deviceTone, formatMemory, hostStatusInfo, poolRowLabel } from "../../lib/hosts";
import { Link, navigate } from "../../lib/router";
import type { Host, Pool } from "../../lib/types";
import { DevicesEditor } from "./DevicesEditor";
import { HostStatusPill, ReconnectDialog, RemoveDialog } from "./HostBits";

function Facts({ host, now }: { host: Host; now: number }) {
  const f = host.facts;
  const rows: [string, ReactNode][] = [
    ["System", f ? [f.os, f.arch].filter(Boolean).join(" · ") || "—" : "—"],
    ["Cores", f?.cpus ? String(f.cpus) : "—"],
    ["Memory", f ? formatMemory(f.memoryMb) : "—"],
    ["Xcode", f?.xcode ?? "—"],
    ["Agent", f?.agentVersion ? <code key="v">{f.agentVersion}</code> : "—"],
    ["Agent URL", host.agentUrl ? <code key="u">{host.agentUrl}</code> : "—"],
    ["Room for", host.capacity !== undefined ? `${host.capacity} devices` : "—"],
    ["Last seen", host.lastSeenMs ? formatRelative(host.lastSeenMs, now) : "Never"],
    ["Joined", host.joinedMs ? formatClock(host.joinedMs) : "Not yet"],
  ];
  return (
    <section aria-labelledby="facts-heading">
      <h2 id="facts-heading" className="section-title">
        This Mac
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

function DevicesTable({ host, pools }: { host: Host; pools: Pool[] }) {
  if (host.devices.length === 0) {
    return (
      <section className="panel" aria-labelledby="devices-heading">
        <h2 id="devices-heading" className="section-title">
          Devices now
        </h2>
        <p className="faint">
          {host.plan.length > 0 ? "Starting the simulators. They show up here in a minute." : "No devices running."}
        </p>
      </section>
    );
  }
  return (
    <section className="panel" aria-labelledby="devices-heading">
      <h2 id="devices-heading" className="section-title">
        Devices now <span className="faint">{host.busy} busy</span>
      </h2>
      <div className="table-wrap table-wrap--flat">
        <table className="devices">
          <thead>
            <tr>
              <th scope="col">Device</th>
              <th scope="col">Kind</th>
              <th scope="col">State</th>
              <th scope="col">Session</th>
            </tr>
          </thead>
          <tbody>
            {host.devices.map((d) => (
              <tr key={d.id}>
                <td data-label="Device" className="mono">
                  {d.id}
                </td>
                <td data-label="Kind">
                  {poolRowLabel(d.pool, pools) !== d.pool
                    ? poolRowLabel(d.pool, pools)
                    : [d.deviceName, `${d.platform === "ios" ? "iOS" : "Android"} ${d.osVersion}`].join(" · ")}
                </td>
                <td data-label="State">
                  <span className={`state device-state device-state--${deviceTone(d.state)}`}>
                    <span className="state__dot" aria-hidden="true" />
                    {deviceStateLabel(d.state)}
                  </span>
                </td>
                <td data-label="Session">
                  {d.session ? (
                    <Link to={`/sessions/${encodeURIComponent(d.session)}`} className="mono">
                      {d.session}
                    </Link>
                  ) : (
                    <span className="faint">—</span>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}

function Actions({
  host,
  onChanged,
  onReconnect,
  onRemove,
}: {
  host: Host;
  onChanged: () => void;
  onReconnect: () => void;
  onRemove: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const draining = host.mode === "draining";

  const toggle = async () => {
    setBusy(true);
    setError(null);
    try {
      await (draining ? api.resumeHost(host.name) : api.drainHost(host.name));
      onChanged();
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "That did not work.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="host-actions">
      <div className="host-actions__row">
        {host.status !== "waiting" ? (
          <button
            type="button"
            className="button"
            onClick={() => void toggle()}
            disabled={busy}
            title={draining ? "Take new tests again" : "Stop taking new tests and let running ones finish"}
          >
            {busy ? "One moment…" : draining ? "Resume" : "Drain"}
          </button>
        ) : null}
        <button type="button" className="button" onClick={onReconnect}>
          Reconnect
        </button>
        <button type="button" className="button button--danger" onClick={onRemove}>
          Remove host
        </button>
      </div>
      {error ? <Notice>{error}</Notice> : null}
    </div>
  );
}

export function HostDetailPage({ name }: { name: string }) {
  const { expired } = useAuth();
  const q = usePoll(() => api.host(name), 4000, `host:${name}`, expired);
  const pools = usePoll(() => api.pools(), 15000, "pools-host", expired);
  const now = useNow(5000);
  const [dialog, setDialog] = useState<"reconnect" | "remove" | null>(null);
  const h = q.data;

  if (q.error?.status === 404) {
    return (
      <EmptyState title="No such host">
        <p>
          It may have been removed. <Link to="/hosts">Back to hosts</Link>
        </p>
      </EmptyState>
    );
  }

  const info = h ? hostStatusInfo(h, now) : undefined;
  const readOnly = h?.source === "config";

  return (
    <div className="detail">
      <nav className="crumbs" aria-label="Breadcrumb">
        <Link to="/hosts">Hosts</Link> <span aria-hidden="true">/</span> <span className="mono">{name}</span>
      </nav>
      {q.error && q.error.status !== 401 ? <Notice>{q.error.message}</Notice> : null}
      {!h || !info ? (
        <p className="loading" role="status">
          Finding the Mac…
        </p>
      ) : (
        <>
          <header className="detail__head">
            <div className="detail__title">
              <h1 className="mono host-title">{h.name}</h1>
              <HostStatusPill host={h} now={now} />
            </div>
            {readOnly ? null : (
              <Actions
                host={h}
                onChanged={q.refresh}
                onReconnect={() => setDialog("reconnect")}
                onRemove={() => setDialog("remove")}
              />
            )}
          </header>
          <p className="host-detail__status faint">{info.detail}</p>
          {readOnly ? (
            <Notice tone="info">
              This Mac comes from the Helm values, so it is changed there, not here.
            </Notice>
          ) : null}
          {h.reachable === false ? (
            <Notice>
              <strong>The farm can&apos;t reach this Mac{h.agentUrl ? ` at ${h.agentUrl}` : ""}.</strong>{" "}
              {h.reachError ? <span className="mono">{h.reachError}</span> : null}
              <br />
              Tests can&apos;t use its devices until this is fixed. Check the Mac&apos;s firewall, or Reconnect and run the
              join command with <code>--advertise &lt;address the farm can reach&gt;</code> added at the end.
            </Notice>
          ) : null}
          <div className="detail__grid">
            <div className="detail__main stack-l">
              {readOnly ? null : h.facts ? (
                <DevicesEditor host={h} pools={pools.data ?? []} onSaved={q.refresh} />
              ) : (
                <section className="panel connect-first">
                  <h2 className="section-title">What it runs</h2>
                  <p>Connect the Mac first to see what it can run.</p>
                  <button type="button" className="button button--primary" onClick={() => setDialog("reconnect")}>
                    Reconnect
                  </button>
                </section>
              )}
              <DevicesTable host={h} pools={pools.data ?? []} />
            </div>
            <aside className="detail__side">
              <Facts host={h} now={now} />
            </aside>
          </div>
          {dialog === "reconnect" ? (
            <ReconnectDialog name={h.name} onClose={() => setDialog(null)} onJoined={q.refresh} />
          ) : null}
          {dialog === "remove" ? (
            <RemoveDialog host={h} onClose={() => setDialog(null)} onRemoved={() => navigate("/hosts")} />
          ) : null}
        </>
      )}
    </div>
  );
}
