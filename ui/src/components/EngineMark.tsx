const MARKS: Record<string, string> = {
  chromium: "Cr",
  firefox: "Fx",
  webkit: "Wk",
  android: "An",
  ios: "iO",
};

/** A small monogram for an engine or platform, like the end grain of a log. */
export function EngineMark({ engine }: { engine: string }) {
  return (
    <span className={`engine-mark engine-mark--${engine}`} aria-hidden="true">
      {MARKS[engine] ?? engine.slice(0, 2)}
    </span>
  );
}
