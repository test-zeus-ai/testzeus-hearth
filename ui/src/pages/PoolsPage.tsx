import { EngineMark } from "../components/EngineMark";
import { CapacityBar, EmptyState, Notice, PageHeader } from "../components/bits";
import { api } from "../lib/api";
import { useAuth } from "../lib/auth";
import { poolSubtitle, protocolLabel } from "../lib/format";
import { usePoll } from "../lib/hooks";
import type { Pool } from "../lib/types";

function PoolCard({ pool }: { pool: Pool }) {
  const mark = pool.kind === "device" ? (pool.platform ?? "android") : (pool.engine ?? "chromium");
  const busy = pool.leased > 0;
  return (
    <li className={`pool${busy ? " pool--busy" : ""}`}>
      <div className="pool__head">
        <EngineMark engine={mark} />
        <div className="pool__names">
          <h3 className="pool__name mono">{pool.name}</h3>
          <p className="pool__sub">{poolSubtitle(pool)}</p>
        </div>
        <span className="pool__proto">{protocolLabel(pool.protocol)}</span>
      </div>
      <CapacityBar pool={pool} />
      {pool.playwrightVersion ? (
        <p className="pool__foot faint">
          Clients need Playwright <strong>{pool.playwrightVersion}.x</strong>
        </p>
      ) : null}
    </li>
  );
}

function PoolGroup({ title, pools }: { title: string; pools: Pool[] }) {
  if (pools.length === 0) return null;
  const busy = pools.reduce((n, p) => n + p.leased, 0);
  const queued = pools.reduce((n, p) => n + p.queued, 0);
  return (
    <section className="pool-group" aria-label={title}>
      <h2 className="section-title">
        {title}{" "}
        <span className="faint">
          {busy} busy · {queued} queued
        </span>
      </h2>
      <ul className="pools">
        {pools.map((p) => (
          <PoolCard key={p.name} pool={p} />
        ))}
      </ul>
    </section>
  );
}

export function PoolsPage() {
  const { expired } = useAuth();
  const q = usePoll(() => api.pools(), 3000, "pools", expired);
  const pools = q.data ?? [];
  return (
    <>
      <PageHeader title="Pools" kicker="Warm logs, ready to catch" />
      {q.error && q.error.status !== 401 ? <Notice>{q.error.message}</Notice> : null}
      {q.loading && !q.data ? (
        <p className="loading" role="status">
          Counting logs…
        </p>
      ) : pools.length === 0 ? (
        <EmptyState title="No pools yet">
          <p>
            Add a <code>BrowserPool</code> or <code>DevicePool</code> resource to the cluster.
          </p>
        </EmptyState>
      ) : (
        <>
          <PoolGroup title="Browsers" pools={pools.filter((p) => p.kind === "browser")} />
          <PoolGroup title="Devices" pools={pools.filter((p) => p.kind === "device")} />
        </>
      )}
    </>
  );
}
