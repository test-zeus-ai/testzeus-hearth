import { useMemo } from "react";
import { EmptyState, Notice, PageHeader } from "../../components/bits";
import { api } from "../../lib/api";
import { useAuth } from "../../lib/auth";
import {
  applyFilter,
  countByState,
  enginesIn,
  filterFromSearch,
  filterToSearch,
  sortSessions,
  type SessionFilter,
} from "../../lib/filters";
import { useNow, usePoll } from "../../lib/hooks";
import { Link, navigate, useLocation } from "../../lib/router";
import { SessionFilters } from "./SessionFilters";
import { SessionTable } from "./SessionTable";

export const POLL_MS = 2000;

export function SessionsPage() {
  const { expired } = useAuth();
  const loc = useLocation();
  const filter = useMemo(() => filterFromSearch(loc.search), [loc.search]);
  const sessions = usePoll(() => api.sessions({ limit: 100 }), POLL_MS, "sessions", expired);
  const me = usePoll(() => api.me(), POLL_MS * 5, "me", expired);
  const now = useNow(1000);

  const all = useMemo(() => sessions.data ?? [], [sessions.data]);
  const counts = useMemo(() => countByState(all), [all]);
  const engines = useMemo(() => enginesIn(all), [all]);
  const shown = useMemo(() => sortSessions(applyFilter(all, filter)), [all, filter]);

  const setFilter = (f: SessionFilter) => navigate(`/${filterToSearch(f)}`, { replace: true });
  const live = counts.running + counts.finishing;
  const limit = me.data ? (me.data.maxSessions === 0 ? "no limit" : `${me.data.activeSessions} of ${me.data.maxSessions} in use`) : "";

  return (
    <>
      <PageHeader
        title="Sessions"
        kicker={
          <>
            <span className={live > 0 ? "kicker-live" : undefined}>
              {live} burning
            </span>
            {" · "}
            {counts.queued} queued{limit ? ` · ${limit}` : ""}
          </>
        }
      />
      <SessionFilters filter={filter} counts={counts} total={all.length} engines={engines} onChange={setFilter} />
      {sessions.error && sessions.error.status !== 401 ? (
        <Notice>
          {sessions.error.message} <button className="link-button" onClick={sessions.refresh}>Retry</button>
        </Notice>
      ) : null}
      {sessions.loading && !sessions.data ? (
        <p className="loading" role="status">
          Stoking the fire…
        </p>
      ) : shown.length > 0 ? (
        <SessionTable sessions={shown} now={now} />
      ) : all.length > 0 ? (
        <EmptyState title="Nothing matches these filters">
          <button className="button" onClick={() => setFilter({ state: "all", engine: "all" })}>
            Clear filters
          </button>
        </EmptyState>
      ) : sessions.data ? (
        <EmptyState title="The hearth is quiet">
          <p>
            No sessions yet. Grab a snippet on the <Link to="/connect">Connect</Link> page and point a test at this farm.
          </p>
        </EmptyState>
      ) : null}
    </>
  );
}
