import { useId } from "react";

interface EmberProps {
  size?: number;
  /** Gently flicker the flame (off under prefers-reduced-motion). */
  alive?: boolean;
  /** Sleepy Ember: eyes closed, for empty states. */
  sleeping?: boolean;
  title?: string;
}

/** Ember, the Hearth mascot: a small blue flame with two eyes on two crossed logs. Colors follow the theme. */
export function Ember({ size = 40, alive = false, sleeping = false, title }: EmberProps) {
  // Several Embers can share a page, so each needs its own gradient ids.
  const id = useId().replace(/:/g, "");
  const outer = `ember-outer-${id}`;
  const inner = `ember-inner-${id}`;
  return (
    <svg
      className={`ember${alive ? " ember--alive" : ""}`}
      width={size}
      height={size}
      viewBox="0 0 64 64"
      role={title ? "img" : undefined}
      aria-hidden={title ? undefined : true}
      aria-label={title}
    >
      {title ? <title>{title}</title> : null}
      <defs>
        <linearGradient id={outer} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" style={{ stopColor: "var(--flame-top)" }} />
          <stop offset="1" style={{ stopColor: "var(--flame-outer)" }} />
        </linearGradient>
        <linearGradient id={inner} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" style={{ stopColor: "var(--flame-inner)" }} />
          <stop offset="1" style={{ stopColor: "var(--flame-core)" }} />
        </linearGradient>
      </defs>
      <circle className="ember__glow" cx="32" cy="34" r="26" />
      <g transform="rotate(-14 32 51)">
        <rect x="9" y="46" width="46" height="9" rx="4.5" fill="var(--log-a)" />
        <ellipse cx="13.5" cy="50.5" rx="3.6" ry="4.1" fill="var(--log-ring)" />
      </g>
      <g transform="rotate(14 32 51)">
        <rect x="9" y="46" width="46" height="9" rx="4.5" fill="var(--log-b)" />
        <ellipse cx="50.5" cy="50.5" rx="3.6" ry="4.1" fill="var(--log-ring)" />
      </g>
      <g className="ember__flame">
        <path
          d="M32 5C36 13 47 19 47 32C47 41.5 40.5 48 32 48C23.5 48 17 41.5 17 32C17 25 21 20.5 24.5 16.5C24.5 21.5 26.5 24.5 29 25C28 18 29 11 32 5Z"
          fill={`url(#${outer})`}
        />
        <path
          d="M32 19C35.5 24.5 41 28.5 41 35C41 40.5 37 45 32 45C27 45 23 40.5 23 35C23 29.5 28.5 25 32 19Z"
          fill={`url(#${inner})`}
        />
        {sleeping ? (
          <g fill="none" stroke="var(--flame-face)" strokeWidth="1.3" strokeLinecap="round">
            <path d="M26.8 35.4Q28.6 36.8 30.4 35.4" />
            <path d="M33.6 35.4Q35.4 36.8 37.2 35.4" />
          </g>
        ) : (
          <g fill="var(--flame-face)">
            <ellipse cx="28.6" cy="35.2" rx="1.7" ry="2.4" />
            <ellipse cx="35.4" cy="35.2" rx="1.7" ry="2.4" />
            <circle cx="29.1" cy="34.3" r="0.6" fill="#ffffff" />
            <circle cx="35.9" cy="34.3" r="0.6" fill="#ffffff" />
          </g>
        )}
        <path d="M30.2 39.6Q32 41.2 33.8 39.6" fill="none" stroke="var(--flame-face)" strokeWidth="1.2" strokeLinecap="round" />
      </g>
    </svg>
  );
}
