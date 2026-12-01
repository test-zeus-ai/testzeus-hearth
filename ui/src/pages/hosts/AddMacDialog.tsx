import { useId, useState, type FormEvent } from "react";
import { Dialog } from "../../components/Dialog";
import { Notice } from "../../components/bits";
import { api, ApiError } from "../../lib/api";
import { hostNameProblem, nextHostName } from "../../lib/hosts";
import { navigate } from "../../lib/router";
import type { Host, JoinCode } from "../../lib/types";
import { JoinCommand, JoinWaiter } from "./HostBits";

type Step = { at: "name" } | { at: "join"; code: JoinCode; like?: string } | { at: "joined"; host: Host; like?: string };

/** Add a Mac: name it, run one line on it, then choose what it runs. */
export function AddMacDialog({ hosts, onClose, onAdded }: { hosts: Host[]; onClose: () => void; onAdded: () => void }) {
  const taken = hosts.map((h) => h.name);
  const templates = hosts.filter((h) => h.source === "farm" && h.plan.length > 0);
  const [name, setName] = useState(() => nextHostName(taken));
  const [like, setLike] = useState("");
  const [touched, setTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [step, setStep] = useState<Step>({ at: "name" });
  const nameId = useId();
  const helpId = useId();
  const problem = hostNameProblem(name.trim(), taken);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (problem) return;
    setBusy(true);
    setError(null);
    try {
      const code = await api.addHost(name.trim(), like || undefined);
      setStep({ at: "join", code, like: like || undefined });
      onAdded();
    } catch (err) {
      setError(err instanceof ApiError ? err.message : "Could not add the Mac.");
    } finally {
      setBusy(false);
    }
  };

  const open = (n: string) => {
    onClose();
    navigate(`/hosts/${encodeURIComponent(n)}`);
  };

  if (step.at === "join") {
    const n = step.code.host;
    return (
      <Dialog
        title={`Connect ${n}`}
        onClose={onClose}
        footer={
          <button type="button" className="button button--quiet" onClick={onClose}>
            Finish later
          </button>
        }
      >
        <JoinCommand code={step.code} />
        <JoinWaiter name={n} onJoined={(host) => setStep({ at: "joined", host, like: step.like })} />
      </Dialog>
    );
  }

  if (step.at === "joined") {
    const n = step.host.name;
    return (
      <Dialog
        title={`${n} joined`}
        onClose={onClose}
        footer={
          <button type="button" className="button button--primary" onClick={() => open(n)}>
            {step.like ? `Open ${n}` : "Choose devices"}
          </button>
        }
      >
        <p className="join__ok">
          <strong>{n} is connected.</strong>{" "}
          {step.like
            ? `It starts the same devices as ${step.like}. You can change them on its page.`
            : "Now pick which simulators it should run."}
        </p>
      </Dialog>
    );
  }

  return (
    <Dialog
      title="Add a Mac"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="button button--quiet" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" form="add-mac" className="button button--primary" disabled={busy}>
            {busy ? "Adding…" : "Next: get the command"}
          </button>
        </>
      }
    >
      <p className="faint">iOS simulators run on macOS, so every Mac you add gives the farm more iPhones and iPads.</p>
      <form id="add-mac" className="stack" onSubmit={(e) => void submit(e)} noValidate>
        <div className="field">
          <label className="field__label" htmlFor={nameId}>
            Name
          </label>
          <input
            id={nameId}
            className="input input--mono"
            value={name}
            onChange={(e) => setName(e.target.value)}
            onBlur={() => setTouched(true)}
            aria-invalid={touched && problem ? true : undefined}
            aria-describedby={helpId}
            autoComplete="off"
            spellCheck={false}
            maxLength={64}
            data-autofocus
          />
          <span id={helpId} className={touched && problem ? "field__error" : "field__help"}>
            {touched && problem ? problem : "Lowercase letters, digits and dashes, like mac-mini-3."}
          </span>
        </div>
        {templates.length > 0 ? (
          <label className="select-field">
            <span className="select-field__label">Devices</span>
            <select className="select" value={like} onChange={(e) => setLike(e.target.value)}>
              <option value="">Choose after it joins</option>
              {templates.map((h) => (
                <option key={h.name} value={h.name}>
                  Same devices as {h.name}
                </option>
              ))}
            </select>
          </label>
        ) : null}
      </form>
      {error ? <Notice>{error}</Notice> : null}
    </Dialog>
  );
}
