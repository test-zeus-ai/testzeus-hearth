import { useRef, useState } from "react";
import { Notice } from "../../components/bits";
import { api, ApiError } from "../../lib/api";
import {
  capacityFit,
  clampCount,
  defaultDeviceType,
  defaultRuntime,
  MAX_PER_ROW,
  planLines,
  planTotal,
  poolRowLabel,
  rowsFromPlan,
  type EditorRow,
} from "../../lib/hosts";
import type { Host, HostFacts, Pool } from "../../lib/types";

function Stepper({ value, label, onChange }: { value: number; label: string; onChange: (n: number) => void }) {
  return (
    <div className="stepper" role="group" aria-label={`${label}: how many`}>
      <button
        type="button"
        className="stepper__btn"
        onClick={() => onChange(value - 1)}
        disabled={value <= 1}
        aria-label={`One fewer ${label}`}
      >
        −
      </button>
      <input
        className="stepper__input"
        type="number"
        inputMode="numeric"
        min={1}
        max={MAX_PER_ROW}
        value={value}
        aria-label={`How many ${label}`}
        onChange={(e) => onChange(Number(e.target.value))}
      />
      <button
        type="button"
        className="stepper__btn"
        onClick={() => onChange(value + 1)}
        disabled={value >= MAX_PER_ROW}
        aria-label={`One more ${label}`}
      >
        +
      </button>
    </div>
  );
}

function rowLabel(r: EditorRow, pools: Pool[]): string {
  if (r.kind === "pool") return poolRowLabel(r.pool, pools);
  if (r.kind === "ios") return `${r.deviceType} · ${r.runtime}`;
  return r.avd;
}

function RowPicker({
  row,
  facts,
  pools,
  onChange,
}: {
  row: EditorRow;
  facts: HostFacts | undefined;
  pools: Pool[];
  onChange: (r: EditorRow) => void;
}) {
  if (row.kind === "pool") {
    return (
      <div className="plan-row__what">
        <span className="plan-row__label">{poolRowLabel(row.pool, pools)}</span>
        <span className="plan-row__pool mono faint">{row.pool}</span>
      </div>
    );
  }
  if (row.kind === "ios") {
    return (
      <div className="plan-row__what plan-row__what--pick">
        <label className="select-field">
          <span className="select-field__label">Simulator</span>
          <select
            className="select"
            value={row.deviceType}
            onChange={(e) => onChange({ ...row, deviceType: e.target.value })}
          >
            {(facts?.iosDeviceTypes ?? [row.deviceType]).map((t) => (
              <option key={t}>{t}</option>
            ))}
          </select>
        </label>
        <label className="select-field">
          <span className="select-field__label">Runtime</span>
          <select className="select" value={row.runtime} onChange={(e) => onChange({ ...row, runtime: e.target.value })}>
            {(facts?.iosRuntimes ?? [row.runtime]).map((t) => (
              <option key={t}>{t}</option>
            ))}
          </select>
        </label>
      </div>
    );
  }
  return (
    <div className="plan-row__what plan-row__what--pick">
      <label className="select-field">
        <span className="select-field__label">Android emulator</span>
        <select className="select" value={row.avd} onChange={(e) => onChange({ ...row, avd: e.target.value })}>
          {(facts?.androidAvds ?? [row.avd]).map((t) => (
            <option key={t}>{t}</option>
          ))}
        </select>
      </label>
    </div>
  );
}

/** Choose what a host runs: rows of [device][how many][remove], checked against its capacity. */
export function DevicesEditor({ host, pools, onSaved }: { host: Host; pools: Pool[]; onSaved: (h: Host) => void }) {
  const [draft, setDraft] = useState<EditorRow[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const nextKey = useRef(0);
  const rows = draft ?? rowsFromPlan(host.plan);
  const dirty = draft !== null;
  const facts = host.facts;
  const total = planTotal(rows);
  const fit = capacityFit(total, host.capacity);
  const canIos = (facts?.iosDeviceTypes.length ?? 0) > 0 && (facts?.iosRuntimes.length ?? 0) > 0;
  const canAndroid = (facts?.androidAvds.length ?? 0) > 0;

  const edit = (next: EditorRow[] | null) => {
    setDraft(next);
    setSaved(false);
    setError(null);
  };
  const update = (key: string, r: EditorRow) => edit(rows.map((x) => (x.key === key ? r : x)));
  const remove = (key: string) => edit(rows.filter((x) => x.key !== key));
  const key = () => {
    nextKey.current += 1;
    return `new:${nextKey.current}`;
  };
  const addIos = () => {
    if (!facts) return;
    const deviceType = defaultDeviceType(facts.iosDeviceTypes);
    const runtime = defaultRuntime(facts.iosRuntimes);
    if (!deviceType || !runtime) return;
    edit([...rows, { key: key(), kind: "ios", deviceType, runtime, count: 1 }]);
  };
  const addAndroid = () => {
    const avd = facts?.androidAvds[0];
    if (avd) edit([...rows, { key: key(), kind: "android", avd, count: 1 }]);
  };

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      const h = await api.setPlan(host.name, planLines(rows));
      setDraft(null);
      setSaved(true);
      onSaved(h);
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Could not save the devices.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="panel" aria-labelledby="plan-heading">
      <div className="panel__head">
        <h2 id="plan-heading" className="section-title">
          What it runs
        </h2>
        <span className={`fit${fit.ok ? "" : " fit--over"}`} aria-live="polite">
          <strong>{fit.label}</strong> {host.capacity !== undefined ? "devices" : ""}
        </span>
      </div>
      {rows.length === 0 ? (
        <p className="faint plan-empty">Nothing yet. Add the simulators this Mac should keep warm.</p>
      ) : (
        <ul className="plan-rows" aria-label="Devices to run">
          {rows.map((r) => {
            const label = rowLabel(r, pools);
            return (
              <li key={r.key} className="plan-row">
                <RowPicker row={r} facts={facts} pools={pools} onChange={(n) => update(r.key, n)} />
                <Stepper
                  value={r.count}
                  label={label}
                  onChange={(n) => update(r.key, { ...r, count: Math.max(1, clampCount(n)) })}
                />
                <button
                  type="button"
                  className="button button--small button--quiet"
                  onClick={() => remove(r.key)}
                  aria-label={`Remove ${label}`}
                >
                  Remove
                </button>
              </li>
            );
          })}
        </ul>
      )}
      <div className="plan-add" role="group" aria-label="Add devices">
        {canIos ? (
          <button type="button" className="button button--small" onClick={addIos}>
            + Add iOS simulators
          </button>
        ) : null}
        {canAndroid ? (
          <button type="button" className="button button--small" onClick={addAndroid}>
            + Add Android emulators
          </button>
        ) : null}
        {!canIos && !canAndroid && facts ? (
          <span className="faint">
            This Mac reports no simulators. Install Xcode and an iOS runtime, then they show up here.
          </span>
        ) : null}
      </div>
      {!fit.ok ? (
        <p className="fit__reason" id="fit-reason">
          {fit.reason}
        </p>
      ) : null}
      {error ? <Notice>{error}</Notice> : null}
      {saved && !dirty ? <Notice tone="info">Saved. The Mac starts or stops simulators to match.</Notice> : null}
      <div className="plan-actions">
        <button
          type="button"
          className="button button--primary"
          onClick={() => void save()}
          disabled={!dirty || !fit.ok || busy}
          aria-describedby={!fit.ok ? "fit-reason" : undefined}
        >
          {busy ? "Saving…" : "Save devices"}
        </button>
        {dirty ? (
          <button type="button" className="button button--quiet" onClick={() => edit(null)}>
            Undo changes
          </button>
        ) : null}
      </div>
    </section>
  );
}
