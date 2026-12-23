import { useState } from "react";
import { artifactUrl } from "../../lib/api";
import type { Session } from "../../lib/types";

const VIDEO_NAMES = ["video.mp4", "video.webm"];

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
          {session.state === "finishing" && session.video !== "off"
            ? "The recording is being uploaded. It will appear here in a moment."
            : video
              ? "The recording could not be played here. Download it from the list below."
              : session.video === "off"
                ? "The client turned the recording of this session off."
                : "No recording was kept for this session."}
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
      {session.artifacts.length === 0 ? (
        <p className="faint">Nothing stored yet.</p>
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
