import { useState, type FormEvent } from "react";
import { Ember } from "../components/Ember";
import { ThemeToggle } from "../components/Layout";
import { Wordmark } from "../components/Wordmark";
import { Notice } from "../components/bits";
import { ApiError } from "../lib/api";
import { useAuth } from "../lib/auth";

export function SignIn({ reason }: { reason?: string }) {
  const { login } = useAuth();
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const k = key.trim();
    if (!k) {
      setError("Paste an API key first.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await login(k);
    } catch (err) {
      setError(
        err instanceof ApiError && err.status === 401
          ? "That key was not accepted. Check it and try again."
          : err instanceof ApiError
            ? err.message
            : "Sign-in failed.",
      );
      setBusy(false);
    }
  };

  return (
    <div className="signin">
      <div className="signin__theme">
        <ThemeToggle />
      </div>
      <main className="signin__card" id="main">
        <div className="signin__mascot">
          <Ember size={80} alive title="Ember, the Hearth mascot" />
        </div>
        <h1 className="signin__title">Welcome to the hearth</h1>
        <p className="signin__lede">
          Every log here is a browser or a device. Paste your team&rsquo;s API key to see what is burning.
        </p>
        {reason ? <Notice tone="info">{reason}</Notice> : null}
        <form className="signin__form" onSubmit={(e) => void submit(e)} noValidate>
          <label htmlFor="api-key" className="field__label">
            API key
          </label>
          <input
            id="api-key"
            className="input input--mono"
            type="password"
            autoComplete="off"
            spellCheck={false}
            value={key}
            onChange={(e) => setKey(e.target.value)}
            aria-describedby="api-key-help"
            aria-invalid={error ? true : undefined}
            disabled={busy}
            autoFocus
          />
          <p id="api-key-help" className="field__help">
            Create one with <code>hearth keys create &lt;team&gt;</code>. The key stays in this tab only.
          </p>
          {error ? <Notice>{error}</Notice> : null}
          <button className="button button--primary button--wide" type="submit" disabled={busy}>
            {busy ? "Lighting up…" : "Sign in"}
          </button>
        </form>
        <p className="signin__maker">
          Hearth, an open-source farm by <Wordmark className="brand__wordmark" />
        </p>
      </main>
    </div>
  );
}
