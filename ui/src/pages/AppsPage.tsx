import { useRef, useState, type ChangeEvent, type DragEvent } from "react";
import { CopyButton, EmptyState, Notice, PageHeader } from "../components/bits";
import { api, ApiError } from "../lib/api";
import { useAuth } from "../lib/auth";
import { formatBytes, formatClock, shortHash } from "../lib/format";
import { usePoll } from "../lib/hooks";

const ACCEPT = ".apk,.zip";

/** Android .apk, or an iOS simulator .app packed as .zip. */
export function isUploadable(name: string): boolean {
  const n = name.toLowerCase();
  return n.endsWith(".apk") || n.endsWith(".zip");
}

function Uploader({ onUploaded }: { onUploaded: () => void }) {
  const input = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [message, setMessage] = useState<{ tone: "fail" | "info"; text: string } | null>(null);
  const [over, setOver] = useState(false);

  const upload = async (file: File) => {
    if (!isUploadable(file.name)) {
      setMessage({ tone: "fail", text: "Choose an .apk, or a simulator .app packed as .zip." });
      return;
    }
    setBusy(file.name);
    setMessage(null);
    try {
      const app = await api.uploadApp(file);
      setMessage({ tone: "info", text: `Uploaded ${app.name}. Reference it as ${app.ref}` });
      onUploaded();
    } catch (e) {
      setMessage({ tone: "fail", text: e instanceof ApiError ? e.message : "Upload failed." });
    } finally {
      setBusy(null);
      if (input.current) input.current.value = "";
    }
  };

  const onPick = (e: ChangeEvent<HTMLInputElement>) => {
    const f = e.target.files?.[0];
    if (f) void upload(f);
  };
  const onDrop = (e: DragEvent<HTMLLabelElement>) => {
    e.preventDefault();
    setOver(false);
    const f = e.dataTransfer.files[0];
    if (f) void upload(f);
  };

  return (
    <div className="uploader">
      <label
        className={`dropzone${over ? " dropzone--over" : ""}${busy ? " dropzone--busy" : ""}`}
        onDragOver={(e) => {
          e.preventDefault();
          setOver(true);
        }}
        onDragLeave={() => setOver(false)}
        onDrop={onDrop}
      >
        <input
          ref={input}
          className="visually-hidden"
          type="file"
          accept={ACCEPT}
          onChange={onPick}
          disabled={busy !== null}
          aria-describedby="upload-help"
        />
        <span className="dropzone__title">{busy ? `Uploading ${busy}…` : "Upload an app"}</span>
        <span id="upload-help" className="dropzone__help">
          Drop a file here or choose one: Android <code>.apk</code>, or an iOS simulator <code>.app</code> as{" "}
          <code>.zip</code>.
        </span>
      </label>
      {message ? <Notice tone={message.tone}>{message.text}</Notice> : null}
    </div>
  );
}

export function AppsPage() {
  const { expired } = useAuth();
  const q = usePoll(() => api.apps(), 0, "apps", expired);
  const apps = [...(q.data ?? [])].sort((a, b) => b.uploadedMs - a.uploadedMs);
  return (
    <>
      <PageHeader title="Apps" kicker="Uploaded once, referenced by hash" />
      <Uploader onUploaded={q.refresh} />
      {q.error && q.error.status !== 401 ? <Notice>{q.error.message}</Notice> : null}
      {q.loading && !q.data ? (
        <p className="loading" role="status">
          Loading apps…
        </p>
      ) : apps.length === 0 ? (
        <EmptyState title="No apps yet">
          <p>Upload a build above, then pass its reference as <code>appium:app</code>.</p>
        </EmptyState>
      ) : (
        <ul className="apps" aria-label="Uploaded apps">
          {apps.map((a) => (
            <li key={a.sha256} className="app">
              <div className="app__main">
                <p className="app__name">{a.name}</p>
                <p className="app__meta faint">
                  {formatBytes(a.size)} · uploaded {formatClock(a.uploadedMs)} ·{" "}
                  <span className="mono" title={a.sha256}>
                    sha256 {shortHash(a.sha256)}
                  </span>
                </p>
              </div>
              <div className="app__ref">
                <code className="app__code">{a.ref}</code>
                <CopyButton text={a.ref} label="Copy reference" />
              </div>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
