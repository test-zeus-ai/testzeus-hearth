import { useState } from "react";
import { Notice } from "../../components/bits";
import { artifactUrl } from "../../lib/api";
import type { Session } from "../../lib/types";

const VIDEO_NAMES = ["video.mp4", "video.webm"];

/** How `artifactError` starts an entry about the recording, or says that no file could be read. */
const VIDEO_LOST = /(^|; )((video\.(mp4|webm)|the video) was not saved|the session's files could not be read)/;

const ARTIFACT_HINTS: Record<string, string> = {
  "video.mp4": "Screen recording",
  "video.webm": "Screen recording",
  "trace.zip": "Playwright trace",
  "network.har": "Network log (masked)",
};

function hint(name: string): string {
  if (ARTIFACT_HINTS[name]) return ARTIFACT_HINTS[name];
  if (name.startsWith("logs/")) return "Log";
  if (name.startsWith("screenshots/")) return "Screenshot";
  if (name.startsWith("downloads/")) return "Download";
  return "File";
}

/** Why there is no player: `video` is the recording's name if there is one that did not play. */
function noVideoMessage(session: Session, video: string | undefined): string {
  if (video) return "The recording could not be played here. Download it from the list below.";
  if (session.video === "off") return "The client turned the recording of this session off.";
  if (session.state === "finishing") return "The recording is being uploaded. It will appear here in a moment.";
  if (VIDEO_LOST.test(session.artifactError ?? "")) {
    return session.state === "failed"
      ? "The recording was lost."
      : "The recording was lost; the session itself is not affected.";
  }
  return "No recording was kept for this session.";
}

export function Replay({ session }: { session: Session }) {
  const video = VIDEO_NAMES.find((n) => session.artifacts.includes(n));
  const [videoFailed, setVideoFailed] = useState(false);
  return (
    <section className="replay" aria-labelledby="replay-heading">
      <h2 id="replay-heading" className="section-title">
        Recording
      </h2>
      {video && !videoFailed ? (
        <video
          className="replay__video"
          controls
          preload="metadata"
          src={artifactUrl(session.id, video)}
          onError={() => setVideoFailed(true)}
        >
          <a href={artifactUrl(session.id, video)}>Download the recording</a>
        </video>
      ) : (
        <p className="replay__none">
          {noVideoMessage(session, video)}
        </p>
      )}
    </section>
  );
}

export function Artifacts({ session }: { session: Session }) {
  return (
    <section aria-labelledby="artifacts-heading">
      <h2 id="artifacts-heading" className="section-title">
        Artifacts <span className="faint">{session.artifacts.length}</span>
      </h2>
      {session.artifactError ? <Notice tone="info">{session.artifactError}</Notice> : null}
      {session.artifacts.length === 0 ? (
        session.artifactError ? null : <p className="faint">Nothing stored yet.</p>
      ) : (
        <ul className="artifacts">
          {session.artifacts.map((name) => (
            <li key={name} className="artifact">
              <a className="artifact__link" href={artifactUrl(session.id, name)} download={name.split("/").pop()}>
                <span className="artifact__name mono">{name}</span>
                <span className="artifact__hint">{hint(name)}</span>
              </a>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
