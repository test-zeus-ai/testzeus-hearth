import { useState } from "react";
import { liveUrl } from "../../lib/api";
import type { Size } from "../../lib/control";
import { ControlSurface } from "./ControlSurface";
import { useControl } from "./useControl";

const STATUS_TEXT = {
  off: "Watching",
  connecting: "Connecting…",
  open: "You have control",
  closed: "Control ended",
} as const;

export function LiveView({ sessionId, device }: { sessionId: string; device: boolean }) {
  const [controlling, setControlling] = useState(false);
  const [natural, setNatural] = useState<Size | undefined>(undefined);
  const [broken, setBroken] = useState(false);
  const control = useControl(sessionId, controlling);
  const kind = control.hello?.kind ?? (device ? "device" : "browser");
  const [swapped, setSwapped] = useState(false);
  const base: Size | undefined =
    control.hello && control.hello.width > 0 ? { width: control.hello.width, height: control.hello.height } : natural;
  // After a rotate the stream turns; the hello size does not, so swap it locally.
  const size = base && swapped ? { width: base.height, height: base.width } : base;
  const aspect = size ? `${size.width} / ${size.height}` : device ? "9 / 19" : "16 / 10";
  const landscape = size ? size.width > size.height : false;

  return (
    <section className="live" aria-labelledby="live-heading">
      <div className="live__bar">
        <h2 id="live-heading" className="live__title">
          <span className="live__pulse" aria-hidden="true" />
          Live
        </h2>
        <p className="live__status" role="status">
          {STATUS_TEXT[control.status]}
          {control.status === "open" ? <span className="faint"> · Esc to release</span> : null}
        </p>
        <button
          type="button"
          className={`toggle${controlling ? " toggle--on" : ""}`}
          aria-pressed={controlling}
          onClick={() => setControlling((c) => !c)}
        >
          <span className="toggle__track" aria-hidden="true">
            <span className="toggle__thumb" />
          </span>
          Take control
        </button>
      </div>
      <div
        className={`live__frame${device ? " live__frame--device" : ""}${controlling ? " live__frame--control" : ""}`}
        style={{ aspectRatio: aspect }}
      >
        {broken ? (
          <p className="live__broken">The live picture is not available right now.</p>
        ) : (
          <img
            className="live__img"
            src={liveUrl(sessionId)}
            alt={`Live view of session ${sessionId}`}
            onLoad={(e) => {
              const img = e.currentTarget;
              if (img.naturalWidth > 0) setNatural({ width: img.naturalWidth, height: img.naturalHeight });
            }}
            onError={() => setBroken(true)}
          />
        )}
        {controlling && control.status === "open" ? (
          <ControlSurface kind={kind} natural={size} send={control.send} onRelease={() => setControlling(false)} />
        ) : null}
      </div>
      {controlling && kind === "device" && control.status === "open" ? (
        <div className="device-keys" role="group" aria-label="Device buttons">
          <button type="button" className="button button--small" onClick={() => control.send({ type: "button", name: "home" })}>
            Home
          </button>
          <button type="button" className="button button--small" onClick={() => control.send({ type: "button", name: "back" })}>
            Back
          </button>
          <button
            type="button"
            className="button button--small"
            onClick={() => {
              control.send({ type: "rotate", to: landscape ? "portrait" : "landscape" });
              setSwapped((v) => !v);
            }}
          >
            Rotate to {landscape ? "portrait" : "landscape"}
          </button>
        </div>
      ) : null}
    </section>
  );
}
