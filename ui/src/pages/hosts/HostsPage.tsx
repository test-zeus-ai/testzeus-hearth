import { useState } from "react";
import { EmptyState, Notice, PageHeader } from "../../components/bits";
import { api } from "../../lib/api";
import { useAuth } from "../../lib/auth";
import { formatRelative } from "../../lib/format";
import { useNow, usePoll } from "../../lib/hooks";
import { capacityUse, devicesSummary } from "../../lib/hosts";
import { Link, navigate, useLocation } from "../../lib/router";
import type { Host, Pool } from "../../lib/types";
import { AddMacDialog } from "./AddMacDialog";
import { HostStatusPill } from "./HostBits";

function HostRow({ host, pools, now }: { host: Host; pools: Pool[]; now: number }) {
  const unreachable = host.reachable === false;
  return (
    <li className={`host host--${host.status}`}>
      <div className="host__main">
        <h3 className="host__name mono">
          <Link to={`/hosts/${encodeURIComponent(host.name)}`} className="host__link">
            {host.name}
          </Link>
        </h3>
        <HostStatusPill host={host} now={now} />
        {unreachable ? (
          <span className="badge badge--warn" title={host.reachError}>
            Farm can&apos;t reach it
          </span>
        ) : null}
        {host.source === "config" ? <span className="badge">From Helm values</span> : null}
      </div>
      <p className="host__devices">{devicesSummary(host, pools)}</p>
      <dl className="host__facts">
        <div>
          <dt>Devices</dt>
          <dd>{capacityUse(host)}</dd>
        </div>
        <div>
          <dt>Last seen</dt>
          <dd>{host.lastSeenMs ? formatRelative(host.lastSeenMs, now) : "Never"}</dd>
        </div>
      </dl>
    </li>
  );
}

export function HostsPage() {
  const { expired } = useAuth();
  const loc = useLocation();
  const q = usePoll(() => api.hosts(), 4000, "hosts", expired);
  const pools = usePoll(() => api.pools(), 15000, "pools-hosts", expired);
  const now = useNow(5000);
  const [adding, setAdding] = useState(() => new URLSearchParams(loc.search).has("add"));
  const hosts = [...(q.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));

  const closeAdd = () => {
    setAdding(false);
    if (new URLSearchParams(location.search).has("add")) navigate("/hosts", { replace: true });
  };

  return (
    <>
      <PageHeader title="Hosts" kicker="Macs that keep simulators warm">
        <button type="button" className="button button--primary" onClick={() => setAdding(true)}>
          Add a Mac
        </button>
      </PageHeader>
      {q.error && q.error.status !== 401 ? <Notice>{q.error.message}</Notice> : null}
      {q.loading && !q.data ? (
        <p className="loading" role="status">
          Looking for Macs…
        </p>
      ) : hosts.length === 0 ? (
        <EmptyState title="No Macs yet">
          <p>iOS simulators only run on macOS, so iPhone and iPad capacity comes from Macs, not from the cluster.</p>
          <p>Add one and it joins with a single command run in Terminal.</p>
          <button type="button" className="button button--primary" onClick={() => setAdding(true)}>
            Add a Mac
          </button>
        </EmptyState>
      ) : (
        <ul className="hosts" aria-label="Hosts">
          {hosts.map((h) => (
            <HostRow key={h.name} host={h} pools={pools.data ?? []} now={now} />
          ))}
        </ul>
      )}
      {adding && q.data ? <AddMacDialog hosts={hosts} onClose={closeAdd} onAdded={q.refresh} /> : null}
    </>
  );
}
