import { engineLabel, stateLabel } from "../../lib/format";
import { STATES, type SessionFilter } from "../../lib/filters";
import type { SessionState } from "../../lib/types";

interface Props {
  filter: SessionFilter;
  counts: Record<SessionState, number>;
  total: number;
  engines: string[];
  onChange: (f: SessionFilter) => void;
}

export function SessionFilters({ filter, counts, total, engines, onChange }: Props) {
  const engineOptions = filter.engine !== "all" && !engines.includes(filter.engine) ? [...engines, filter.engine] : engines;
  return (
    <div className="filters">
      <fieldset className="segmented">
        <legend className="visually-hidden">Filter by state</legend>
        <label className="segmented__item">
          <input
            type="radio"
            name="state"
            value="all"
            checked={filter.state === "all"}
            onChange={() => onChange({ ...filter, state: "all" })}
          />
          <span>
            All <span className="segmented__count">{total}</span>
          </span>
        </label>
        {STATES.map((s) => (
          <label key={s} className={`segmented__item segmented__item--${s}`}>
            <input
              type="radio"
              name="state"
              value={s}
              checked={filter.state === s}
              onChange={() => onChange({ ...filter, state: s })}
            />
            <span>
              {stateLabel(s)} <span className="segmented__count">{counts[s]}</span>
            </span>
          </label>
        ))}
      </fieldset>
      <label className="select-field">
        <span className="select-field__label">Engine / platform</span>
        <select
          className="select"
          value={filter.engine}
          onChange={(e) => onChange({ ...filter, engine: e.target.value })}
        >
          <option value="all">All</option>
          {engineOptions.map((e) => (
            <option key={e} value={e}>
              {engineLabel(e)}
            </option>
          ))}
        </select>
      </label>
    </div>
  );
}
