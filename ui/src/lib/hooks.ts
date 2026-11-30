import { useCallback, useEffect, useRef, useState } from "react";
import { ApiError } from "./api";

export interface Poll<T> {
  data: T | undefined;
  error: ApiError | undefined;
  loading: boolean;
  refresh: () => void;
}

function toApiError(e: unknown): ApiError {
  return e instanceof ApiError ? e : new ApiError(0, "unknown", "Something went wrong.");
}

/**
 * Load `fn` now and then every `intervalMs` while the tab is visible (0 = load once).
 * A change of `key` reloads at once and drops the old data.
 */
export function usePoll<T>(
  fn: () => Promise<T>,
  intervalMs: number,
  key: string,
  onUnauthorized?: () => void,
): Poll<T> {
  const [state, setState] = useState<{ key: string; data?: T; error?: ApiError; loading: boolean }>({
    key,
    loading: true,
  });
  const fnRef = useRef(fn);
  const unauthRef = useRef(onUnauthorized);
  const [tick, setTick] = useState(0);

  useEffect(() => {
    fnRef.current = fn;
    unauthRef.current = onUnauthorized;
  });

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const run = async () => {
      if (timer) clearTimeout(timer);
      if (document.visibilityState === "hidden") return;
      try {
        const data = await fnRef.current();
        if (alive) setState({ key, data, loading: false });
      } catch (e) {
        const err = toApiError(e);
        if (err.status === 401) unauthRef.current?.();
        if (alive) setState((prev) => ({ ...prev, key, error: err, loading: false }));
      }
      if (alive && intervalMs > 0) timer = setTimeout(() => void run(), intervalMs);
    };

    const onVisible = () => {
      if (document.visibilityState === "visible") void run();
    };

    void run();
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      alive = false;
      if (timer) clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [intervalMs, key, tick]);

  const refresh = useCallback(() => setTick((t) => t + 1), []);
  const current = state.key === key;
  return {
    data: current ? state.data : undefined,
    error: current ? state.error : undefined,
    loading: !current || state.loading,
    refresh,
  };
}

/** The current time, updated every `intervalMs`. */
export function useNow(intervalMs = 1000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(t);
  }, [intervalMs]);
  return now;
}

/** Copy text; resolves true when it worked. */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}
