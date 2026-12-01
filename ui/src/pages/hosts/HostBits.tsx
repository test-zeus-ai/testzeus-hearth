import { useState } from "react";
import { Dialog } from "../../components/Dialog";
import { Ember } from "../../components/Ember";
import { CopyButton, Notice } from "../../components/bits";
import { api, ApiError } from "../../lib/api";
import { useAuth } from "../../lib/auth";
import { formatDuration } from "../../lib/format";
import { usePoll, useNow } from "../../lib/hooks";
import { hasJoined, hostStatusInfo, joinCommand, plural } from "../../lib/hosts";
import type { Host, JoinCode } from "../../lib/types";

export function HostStatusPill({ host, now }: { host: Host; now: number }) {
  const info = hostStatusInfo(host, now);
  return (
    <span className={`state host-status host-status--${info.tone}`} title={info.detail}>
      <span className="state__dot" aria-hidden="true" />
      {info.label}
    </span>
  );
}

/** The one-time join command, with what to know before running it. */
export function JoinCommand({ code }: { code: JoinCode }) {
  const now = useNow(1000);
  const cmd = joinCommand(location.origin, code.joinCode);
  const left = code.expiresMs - now;
  return (
    <div className="join">
      <p>
        Open <strong>Terminal</strong> on the Mac and run this line:
      </p>
      <div className="join__cmd">
        <pre className="code" tabIndex={0} aria-label="Join command">
          <code data-testid="join-command">{cmd}</code>
        </pre>
        <CopyButton text={cmd} label="Copy command" className="join__copy" />
      </div>
      <p className={`join__expiry${left <= 0 ? " join__expiry--gone" : ""}`} role="status">
        {left > 0
          ? `Valid for 1 hour, works once. ${formatDuration(left)} left.`
          : "This command has expired. Close this and use Reconnect for a new one."}
      </p>
      <ul className="join__notes">
        <li>Run it as the person who stays logged in on the Mac. Simulators need a logged-in session.</li>
        <li>Xcode with at least one iOS runtime must be installed first.</li>
        <li>
          It installs <code>hearth-agent</code> and starts it as a login service, so it comes back after a restart.
        </li>
      </ul>
    </div>
  );
}

/** Polls a host until its agent has used the join code. */
export function JoinWaiter({ name, onJoined }: { name: string; onJoined: (host: Host) => void }) {
  const { expired } = useAuth();
  const [done, setDone] = useState(false);
  const q = usePoll(
    async () => {
      const h = await api.host(name);
      if (hasJoined(h)) {
        setDone(true);
        onJoined(h);
      }
      return h;
    },
    done ? 0 : 2000,
    `join:${name}`,
    expired,
  );
  if (done) return null;
  return (
    <div className="join__wait" role="status">
      <Ember size={36} alive />
      <span>Waiting for {name} to join…</span>
      {q.error && q.error.status !== 401 ? <span className="faint"> ({q.error.message})</span> : null}
    </div>
  );
}

/** Make a new join command for a host that lost its agent or never joined. */
export function ReconnectDialog({ name, onClose, onJoined }: { name: string; onClose: () => void; onJoined: () => void }) {
  const [code, setCode] = useState<JoinCode | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [joined, setJoined] = useState(false);

  const make = async () => {
    setBusy(true);
    setError(null);
    try {
      setCode(await api.joinCode(name));
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Could not make a join command.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      title={`Reconnect ${name}`}
      onClose={onClose}
      footer={
        joined ? (
          <button type="button" className="button button--primary" onClick={onClose}>
            Done
          </button>
        ) : code ? (
          <button type="button" className="button button--quiet" onClick={onClose}>
            Close
          </button>
        ) : (
          <>
            <button type="button" className="button button--quiet" onClick={onClose}>
              Cancel
            </button>
            <button type="button" className="button button--primary" onClick={() => void make()} disabled={busy}>
              {busy ? "Making…" : "Make a join command"}
            </button>
          </>
        )
      }
    >
      {joined ? (
        <p className="join__ok">
          <strong>{name} is connected.</strong> Its devices start in a minute.
        </p>
      ) : code ? (
        <>
          <JoinCommand code={code} />
          <JoinWaiter
            name={name}
            onJoined={() => {
              setJoined(true);
              onJoined();
            }}
          />
        </>
      ) : (
        <p>
          This makes a new one-time command to run on the Mac. Use it when the Mac was reinstalled, its agent was removed,
          or the farm cannot reach it. Any older command stops working.
        </p>
      )}
      {error ? <Notice>{error}</Notice> : null}
    </Dialog>
  );
}

/** Confirm removing a host. With tests running, type the name to confirm. */
export function RemoveDialog({
  host,
  onClose,
  onRemoved,
}: {
  host: Host;
  onClose: () => void;
  onRemoved: (stopped: number) => void;
}) {
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const risky = host.busy > 0;
  const ok = !risky || typed.trim() === host.name;

  const remove = async () => {
    setBusy(true);
    setError(null);
    try {
      const r = await api.removeHost(host.name);
      onRemoved(r.stoppedSessions);
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Could not remove the host.");
      setBusy(false);
    }
  };

  return (
    <Dialog
      title={`Remove ${host.name}?`}
      tone="danger"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="button button--quiet" onClick={onClose} disabled={busy}>
            Keep it
          </button>
          <button type="button" className="button button--danger" onClick={() => void remove()} disabled={!ok || busy}>
            {busy ? "Removing…" : `Remove ${host.name}`}
          </button>
        </>
      }
    >
      <p>
        The farm stops using this Mac and forgets its devices. To use it again later, add it again and run a new join
        command.
      </p>
      {risky ? (
        <>
          <Notice>
            <strong>{plural(host.busy, "running test")} will be stopped.</strong> To let them finish, close this and
            Drain the Mac first.
          </Notice>
          <label className="field">
            <span className="field__label">Type {host.name} to confirm</span>
            <input
              className="input input--mono"
              value={typed}
              onChange={(e) => setTyped(e.target.value)}
              autoComplete="off"
              spellCheck={false}
            />
          </label>
        </>
      ) : null}
      {error ? <Notice>{error}</Notice> : null}
    </Dialog>
  );
}
